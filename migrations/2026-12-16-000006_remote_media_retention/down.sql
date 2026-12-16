-- Larger existing files remain readable until expiry.
ALTER TABLE remote_cache
    DROP CONSTRAINT remote_cache_size_bytes_check,
    ADD CONSTRAINT remote_cache_size_bytes_check CHECK (size_bytes BETWEEN 1 AND 41943040) NOT VALID;
