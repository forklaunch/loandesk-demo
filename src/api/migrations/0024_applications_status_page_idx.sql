-- no-transaction
-- Searching for a status ("submitted", "approved", "declined") is an exact
-- match on applications.status (`ApplicationsService::list`), served together
-- with the page order by this index.
--
-- Built CONCURRENTLY: writes to `applications` continue while the index is
-- built. CONCURRENTLY cannot run in a transaction, and a migration file is sent
-- to PostgreSQL as one query, so this file holds exactly one statement. If the
-- build is interrupted it leaves an INVALID index, and `api --migrate` refuses
-- to finish while one exists: drop that index and run `api --migrate` again.
CREATE INDEX CONCURRENTLY IF NOT EXISTS applications_status_page_idx
    ON applications (tenant_id, status, created_at DESC, id DESC);
