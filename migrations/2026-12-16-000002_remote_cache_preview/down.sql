LOCK TABLE remote_cache IN ACCESS EXCLUSIVE MODE;
-- Let the trigger enqueue every companion before discarding its key.
UPDATE remote_cache SET preview_storage_key = NULL, preview_size_bytes = NULL
    WHERE preview_storage_key IS NOT NULL;
DROP TRIGGER remote_cache_retire_preview ON remote_cache;
DROP FUNCTION remote_cache_retire_preview();
ALTER TABLE remote_cache
    DROP COLUMN preview_storage_key,
    DROP COLUMN preview_size_bytes;
