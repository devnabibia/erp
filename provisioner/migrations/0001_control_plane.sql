CREATE TABLE tenants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    business_name TEXT NOT NULL CHECK (length(trim(business_name)) BETWEEN 1 AND 160),
    slug TEXT NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9](?:[a-z0-9-]{0,46}[a-z0-9])?$'),
    plan_code TEXT NOT NULL DEFAULT 'trial',
    lifecycle_state TEXT NOT NULL DEFAULT 'requested'
        CHECK (lifecycle_state IN ('requested','provisioning','active','suspended','failed','decommissioning')),
    deployment_ref TEXT,
    database_ref TEXT,
    request_key TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE tenant_events (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    event_type TEXT NOT NULL,
    from_state TEXT,
    to_state TEXT,
    note TEXT NOT NULL CHECK (length(trim(note)) BETWEEN 1 AND 1000),
    actor TEXT NOT NULL DEFAULT 'operator',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX tenant_events_tenant_created_idx ON tenant_events(tenant_id, created_at DESC);
CREATE INDEX tenants_state_created_idx ON tenants(lifecycle_state, created_at DESC);

REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC;
