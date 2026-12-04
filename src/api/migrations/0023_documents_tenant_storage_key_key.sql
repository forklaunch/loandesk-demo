-- no-transaction
-- Expand step of making the table's unique keys tenant-scoped: a stored file's
-- key is unique within its tenant (keys also start with the tenant's prefix).
--
-- The 0001 constraint on the key alone stays for now, because the release
-- before this one still relies on it. It is dropped by a later migration,
-- once no running release uses it (migrations/README.md, "Tenant-scoped keys").
--
-- Built CONCURRENTLY: writes to `documents` continue while the index is built.
-- CONCURRENTLY cannot run in a transaction, and a migration file is sent to
-- PostgreSQL as one query, so this file holds exactly one statement. If the
-- build is interrupted it leaves an INVALID index, and `api --migrate` refuses
-- to finish while one exists: drop it (DROP INDEX CONCURRENTLY documents_tenant_storage_key_key)
-- and run `api --migrate` again.
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS documents_tenant_storage_key_key
    ON documents (tenant_id, storage_key);
