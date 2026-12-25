use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

pub enum AppError {
    NotFound(String),
    BadRequest(String),
    Conflict(String),
    Unauthorized,
    Forbidden,
    TooMany(u64),
    Busy,
    Db(sqlx::Error),
}

pub type Result<T> = std::result::Result<T, AppError>;

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::PoolTimedOut => AppError::Busy,
            // statement_timeout cancelled the query.
            sqlx::Error::Database(ref d) if d.code().as_deref() == Some("57014") => AppError::Busy,
            sqlx::Error::RowNotFound => AppError::NotFound("not found".into()),
            sqlx::Error::Database(ref d) if d.is_unique_violation() => {
                AppError::Conflict("duplicate value".into())
            }
            // lock_not_available (our lock_timeout fired) / deadlock_detected: safe for the client to retry.
            sqlx::Error::Database(ref d)
                if matches!(d.code().as_deref(), Some("55P03") | Some("40P01")) =>
            {
                AppError::Conflict(
                    "the system is busy with another operation, please try again".into(),
                )
            }
            // invalid byte sequence (e.g. a NUL in text): bad input.
            sqlx::Error::Database(ref d) if matches!(d.code().as_deref(), Some("22021")) => {
                AppError::BadRequest("text contains unsupported characters".into())
            }
            sqlx::Error::Database(ref d) if d.is_foreign_key_violation() => {
                AppError::BadRequest("referenced record does not exist".into())
            }
            other => AppError::Db(other),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::TooMany(secs) = self {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(axum::http::header::RETRY_AFTER, secs.to_string())],
                Json(json!({ "error": "too many failed sign-in attempts, try again later" })),
            )
                .into_response();
        }
        if let AppError::Busy = self {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                [(axum::http::header::RETRY_AFTER, "2")],
                Json(json!({ "error": "the server is busy, please try again" })),
            )
                .into_response();
        }
        let (status, msg) = match self {
            AppError::NotFound(m) => (StatusCode::NOT_FOUND, m),
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            AppError::Conflict(m) => (StatusCode::CONFLICT, m),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "authentication required".into()),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "insufficient role".into()),
            AppError::TooMany(_) | AppError::Busy => unreachable!(),
            AppError::Db(e) => {
                eprintln!("db error: {e}");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
            }
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}
