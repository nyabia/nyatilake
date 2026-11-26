-- Existing larger objects expire normally. Restrict only future writes on downgrade.
ALTER TABLE remote_cache
    DROP CONSTRAINT remote_cache_size_bytes_check,
    ADD CONSTRAINT remote_cache_size_bytes_check CHECK (size_bytes BETWEEN 1 AND 16777216) NOT VALID;
