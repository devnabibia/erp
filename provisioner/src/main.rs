use axum::{
    body::Body,
    extract::{Path, State},
    http::{header::AUTHORIZATION, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{env, net::SocketAddr};

#[derive(Clone)]
struct AppState { db: PgPool }

#[derive(Serialize)]
struct ApiError { error: String }

fn error(status: StatusCode, message: &'static str) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error: message.into() }))
}

async fn operator_only(
    State(expected): State<String>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let supplied = request.headers().get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("").as_bytes();
    let expected = expected.as_bytes();
    let mut difference = supplied.len() ^ expected.len();
    for index in 0..supplied.len().max(expected.len()) {
        difference |= (supplied.get(index).copied().unwrap_or(0)
            ^ expected.get(index).copied().unwrap_or(0)) as usize;
    }
    if difference != 0 {
        return (StatusCode::UNAUTHORIZED, Json(ApiError {
            error: "operator authentication required".into(),
        })).into_response();
    }
    next.run(request).await
}

#[derive(Deserialize)]
struct CreateTenant {
    business_name: String,
    slug: String,
    #[serde(default = "default_plan")]
    plan_code: String,
    request_key: String,
}
fn default_plan() -> String { "trial".into() }

#[derive(Serialize, sqlx::FromRow)]
struct Tenant {
    id: uuid::Uuid,
    business_name: String,
    slug: String,
    plan_code: String,
    lifecycle_state: String,
    deployment_ref: Option<String>,
    database_ref: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct Transition { to_state: String, note: String }

#[derive(Serialize)]
struct ProvisioningReadiness {
    supabase_access_token: bool,
    supabase_organization_slug: bool,
    render_api_key: bool,
    render_owner_id: bool,
    erp_repository_url: bool,
    erp_branch: bool,
    ready: bool,
}

async fn provisioning_readiness() -> Json<ProvisioningReadiness> {
    let present = |key: &str| env::var(key).map(|v| !v.trim().is_empty()).unwrap_or(false);
    let status = ProvisioningReadiness {
        supabase_access_token: present("SUPABASE_ACCESS_TOKEN"),
        supabase_organization_slug: present("SUPABASE_ORG_SLUG"),
        render_api_key: present("RENDER_API_KEY"),
        render_owner_id: present("RENDER_OWNER_ID"),
        erp_repository_url: present("ERP_REPOSITORY_URL"),
        erp_branch: present("ERP_BRANCH"),
        ready: false,
    };
    let ready = status.supabase_access_token && status.supabase_organization_slug
        && status.render_api_key && status.render_owner_id
        && status.erp_repository_url && status.erp_branch;
    Json(ProvisioningReadiness { ready, ..status })
}

async fn health() -> &'static str { "ok" }

async fn readiness(State(state): State<AppState>) -> Result<&'static str, (StatusCode, Json<ApiError>)> {
    sqlx::query("SELECT 1").execute(&state.db).await
        .map(|_| "ready")
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "database unavailable"))
}

async fn create_tenant(
    State(state): State<AppState>,
    Json(input): Json<CreateTenant>,
) -> Result<(StatusCode, Json<Tenant>), (StatusCode, Json<ApiError>)> {
    let name = input.business_name.trim();
    let slug = input.slug.trim();
    let request_key = input.request_key.trim();
    if name.is_empty() || name.len() > 160
        || request_key.len() < 16 || request_key.len() > 200
        || input.plan_code.trim().is_empty() || input.plan_code.len() > 40
        || slug.len() < 2 || slug.len() > 48
        || !slug.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        || !slug.as_bytes()[0].is_ascii_alphanumeric()
        || !slug.as_bytes()[slug.len()-1].is_ascii_alphanumeric()
    {
        return Err(error(StatusCode::BAD_REQUEST, "invalid tenant details or request key"));
    }

    let mut tx = state.db.begin().await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let inserted = sqlx::query_as::<_, Tenant>(
        "INSERT INTO control.tenants (business_name,slug,plan_code,request_key) VALUES ($1,$2,$3,$4) ON CONFLICT (request_key) DO NOTHING RETURNING id,business_name,slug,plan_code,lifecycle_state,deployment_ref,database_ref,created_at::text,updated_at::text"
    )
    .bind(name).bind(slug).bind(input.plan_code.trim()).bind(request_key)
    .fetch_optional(&mut *tx).await
    .map_err(|_| error(StatusCode::CONFLICT, "slug already exists or tenant details conflict"))?;

    let (tenant, created) = if let Some(row) = inserted {
        sqlx::query("INSERT INTO control.tenant_events (tenant_id,event_type,to_state,note) VALUES ($1,'tenant.created','requested','Customer record reserved; infrastructure not yet provisioned')")
            .bind(row.id).execute(&mut *tx).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not record audit event"))?;
        (row, true)
    } else {
        let row = sqlx::query_as::<_, Tenant>(
            "SELECT id,business_name,slug,plan_code,lifecycle_state,deployment_ref,database_ref,created_at::text,updated_at::text FROM control.tenants WHERE request_key=$1"
        ).bind(request_key).fetch_one(&mut *tx).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "idempotency lookup failed"))?;
        if row.business_name != name || row.slug != slug || row.plan_code != input.plan_code.trim() {
            return Err(error(StatusCode::CONFLICT, "request key was already used for different tenant details"));
        }
        (row, false)
    };
    tx.commit().await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    Ok((if created { StatusCode::CREATED } else { StatusCode::OK }, Json(tenant)))
}

async fn list_tenants(
    State(state): State<AppState>,
) -> Result<Json<Vec<Tenant>>, (StatusCode, Json<ApiError>)> {
    let rows = sqlx::query_as::<_, Tenant>(
        "SELECT id,business_name,slug,plan_code,lifecycle_state,deployment_ref,database_ref,created_at::text,updated_at::text FROM control.tenants ORDER BY created_at DESC LIMIT 500"
    ).fetch_all(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    Ok(Json(rows))
}

async fn get_tenant(
    State(state): State<AppState>,
    Path(id): Path<uuid::Uuid>,
) -> Result<Json<Tenant>, (StatusCode, Json<ApiError>)> {
    let row = sqlx::query_as::<_, Tenant>(
        "SELECT id,business_name,slug,plan_code,lifecycle_state,deployment_ref,database_ref,created_at::text,updated_at::text FROM control.tenants WHERE id=$1"
    ).bind(id).fetch_optional(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "tenant not found"))?;
    Ok(Json(row))
}

fn transition_allowed(from: &str, to: &str) -> bool {
    matches!((from,to),
        ("requested","provisioning" | "failed" | "decommissioning")
        | ("provisioning","active" | "failed")
        | ("active","suspended" | "decommissioning")
        | ("suspended","active" | "decommissioning")
        | ("failed","provisioning" | "decommissioning")
    )
}

async fn transition_tenant(
    State(state): State<AppState>,
    Path(id): Path<uuid::Uuid>,
    Json(input): Json<Transition>,
) -> Result<Json<Tenant>, (StatusCode, Json<ApiError>)> {
    let note = input.note.trim();
    if note.is_empty() || note.len() > 1000 {
        return Err(error(StatusCode::BAD_REQUEST, "a transition note is required"));
    }
    let mut tx = state.db.begin().await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT lifecycle_state FROM control.tenants WHERE id=$1 FOR UPDATE"
    ).bind(id).fetch_optional(&mut *tx).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let from = current.ok_or_else(|| error(StatusCode::NOT_FOUND, "tenant not found"))?;
    if !transition_allowed(&from, &input.to_state) {
        return Err(error(StatusCode::CONFLICT, "lifecycle transition is not allowed"));
    }
    sqlx::query("UPDATE control.tenants SET lifecycle_state=$2,updated_at=now() WHERE id=$1")
        .bind(id).bind(&input.to_state).execute(&mut *tx).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    sqlx::query("INSERT INTO control.tenant_events (tenant_id,event_type,from_state,to_state,note) VALUES ($1,'tenant.state_changed',$2,$3,$4)")
        .bind(id).bind(&from).bind(&input.to_state).bind(note).execute(&mut *tx).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not record audit event"))?;
    let row = sqlx::query_as::<_, Tenant>(
        "SELECT id,business_name,slug,plan_code,lifecycle_state,deployment_ref,database_ref,created_at::text,updated_at::text FROM control.tenants WHERE id=$1"
    ).bind(id).fetch_one(&mut *tx).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    tx.commit().await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    Ok(Json(row))
}

async fn serve(db: PgPool, operator_key: String) -> anyhow::Result<()> {
    let state = AppState { db };
    let protected = Router::new()
        .route("/tenants", post(create_tenant).get(list_tenants))
        .route("/tenants/:id", get(get_tenant))
        .route("/tenants/:id/transition", post(transition_tenant))
        .route("/provisioning/readiness", get(provisioning_readiness))
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(operator_key, operator_only));
    let app = Router::new()
        .route("/health", get(health))
        .route("/ready", get(readiness).with_state(state))
        .merge(protected);
    let address: SocketAddr = env::var("BIND")
        .unwrap_or_else(|_| "0.0.0.0:3001".into()).parse()?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let database_url = env::var("CONTROL_DATABASE_URL")
        .map_err(|_| anyhow::anyhow!("CONTROL_DATABASE_URL is required"))?;
    let operator_key = env::var("PROVISIONER_OPERATOR_KEY")
        .map_err(|_| anyhow::anyhow!("PROVISIONER_OPERATOR_KEY is required"))?;
    if operator_key.len() < 32 {
        anyhow::bail!("PROVISIONER_OPERATOR_KEY must contain at least 32 characters");
    }
    let db = PgPoolOptions::new().max_connections(5)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect(&database_url).await?;
    sqlx::migrate!("./migrations").run(&db).await?;
    serve(db, operator_key).await
}

#[cfg(test)]
mod tests {
    use super::transition_allowed;

    #[test]
    fn lifecycle_transitions_only_follow_the_defined_state_machine() {
        assert!(transition_allowed("requested", "provisioning"));
        assert!(!transition_allowed("provisioning", "active"));
        assert!(transition_allowed("active", "suspended"));
        assert!(transition_allowed("suspended", "active"));
        assert!(transition_allowed("failed", "provisioning"));
        assert!(!transition_allowed("requested", "active"));
        assert!(!transition_allowed("active", "provisioning"));
        assert!(!transition_allowed("decommissioning", "active"));
    }
}
