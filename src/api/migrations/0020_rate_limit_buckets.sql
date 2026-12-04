-- Request rate limits live in the database, so every API instance spends from
-- the same allowance (src/api/api/rate_limit.rs). Before this, each instance
-- kept its own buckets in memory, and N instances allowed N times the limit.
--
-- One row per (limiter, caller): the tokens left and when they were counted.
-- A bucket left alone for a minute is full again, so the worker's scheduled
-- job deletes rows idle for longer than that (src/extraction/lifecycle.rs).
-- Additive only: a new table the previous release does not know about.
CREATE TABLE rate_limit_buckets (
    tenant_id  text NOT NULL DEFAULT current_setting('forklaunch.tenant_id'),
    limiter    text NOT NULL,
    caller     text NOT NULL,
    tokens     double precision NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, limiter, caller)
);
CREATE INDEX rate_limit_buckets_updated_idx ON rate_limit_buckets (tenant_id, updated_at);
ALTER TABLE rate_limit_buckets ENABLE ROW LEVEL SECURITY;
ALTER TABLE rate_limit_buckets FORCE ROW LEVEL SECURITY;
CREATE POLICY forklaunch_tenant_policy ON rate_limit_buckets
    USING (tenant_id = current_setting('forklaunch.tenant_id', true))
    WITH CHECK (tenant_id = current_setting('forklaunch.tenant_id', true));
