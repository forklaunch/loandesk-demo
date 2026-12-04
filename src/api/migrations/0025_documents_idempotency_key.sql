-- Client-supplied Idempotency-Key of an upload request, so a retried request
-- gets its first grant back instead of a second document
-- (`DocumentsService::request_upload`). Additive: a nullable column the
-- previous release does not read; its index is the next migration.
ALTER TABLE documents
    ADD COLUMN idempotency_key text;
