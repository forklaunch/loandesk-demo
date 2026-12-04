-- no-transaction
-- One upload per (uploader, Idempotency-Key) within a tenant, and the lookup a
-- retried upload request makes.
--
-- Built CONCURRENTLY: writes to `documents` continue while the index is built.
-- CONCURRENTLY cannot run in a transaction, and a migration file is sent to
-- PostgreSQL as one query, so this file holds exactly one statement. If the
-- build is interrupted it leaves an INVALID index, and `api --migrate` refuses
-- to finish while one exists: drop that index and run `api --migrate` again.
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS documents_idempotency_idx
    ON documents (tenant_id, uploaded_by, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
