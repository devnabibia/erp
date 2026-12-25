CREATE SCHEMA IF NOT EXISTS control;

-- The control schema may be bootstrapped manually before the service's first
-- startup. Keep this migration safe to run against that existing schema.
CREATE TABLE IF NOT EXISTS control.tenants (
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

CREATE TABLE IF NOT EXISTS control.tenant_events (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES control.tenants(id),
    event_type TEXT NOT NULL,
    from_state TEXT,
    to_state TEXT,
    note TEXT NOT NULL CHECK (length(trim(note)) BETWEEN 1 AND 1000),
    actor TEXT NOT NULL DEFAULT 'operator',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS tenant_events_tenant_created_idx
    ON control.tenant_events(tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS tenants_state_created_idx
    ON control.tenants(lifecycle_state, created_at DESC);
