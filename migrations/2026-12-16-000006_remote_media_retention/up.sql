-- Some development databases ran the pre-release quota version of 000004.
-- Keep all published rows, owners, deadlines, and pending S3 deletions intact.
DROP TRIGGER IF EXISTS remote_cache_added ON remote_cache;
DROP TRIGGER IF EXISTS remote_cache_removed ON remote_cache;
DROP TRIGGER IF EXISTS remote_cache_replaced ON remote_cache;
DROP TRIGGER IF EXISTS remote_cache_emptied ON remote_cache;
DROP FUNCTION IF EXISTS remote_cache_trim(boolean, bigint, bigint, text);
DROP FUNCTION IF EXISTS remote_cache_account();
DROP INDEX IF EXISTS remote_cache_oldest;
DROP FUNCTION IF EXISTS remote_cache_is_icon(text);
DROP TABLE IF EXISTS remote_cache_usage;

ALTER TABLE remote_cache
    DROP CONSTRAINT remote_cache_size_bytes_check,
    ADD CONSTRAINT remote_cache_size_bytes_check CHECK (
        size_bytes BETWEEN 1 AND CASE
            WHEN mime LIKE 'audio/%' OR mime LIKE 'video/%' THEN 134217728
            ELSE 67108864 END
    ) NOT VALID;
