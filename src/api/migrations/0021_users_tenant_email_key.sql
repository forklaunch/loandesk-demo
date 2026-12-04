-- no-transaction
-- Expand step of making the table's unique keys tenant-scoped: a user's email
-- is unique within its tenant. `UsersService::create` now resolves conflicts on
-- this index (`ON CONFLICT (tenant_id, email)`). Once the 0001 constraint is
-- dropped, creating a user cannot fail, or tell anything, because the same
-- email exists in another tenant. (A deployment holds one tenant today.)
--
-- The 0001 constraint on the key alone stays for now, because the release
-- before this one still relies on it. It is dropped by a later migration,
-- once no running release uses it (migrations/README.md, "Tenant-scoped keys").
--
-- Built CONCURRENTLY: writes to `users` continue while the index is built.
-- CONCURRENTLY cannot run in a transaction, and a migration file is sent to
-- PostgreSQL as one query, so this file holds exactly one statement. If the
-- build is interrupted it leaves an INVALID index, and `api --migrate` refuses
-- to finish while one exists: drop it (DROP INDEX CONCURRENTLY users_tenant_email_key)
-- and run `api --migrate` again.
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS users_tenant_email_key
    ON users (tenant_id, email);
