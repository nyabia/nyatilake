DROP INDEX remote_cache_viewer_key, remote_cache_preview_key;
CREATE INDEX remote_cache_lru ON remote_cache(stored_at);
