DROP INDEX remote_cache_lru;
-- The existing preview retirement trigger checks both references before reclaiming.
CREATE INDEX remote_cache_viewer_key ON remote_cache(storage_key);
CREATE INDEX remote_cache_preview_key ON remote_cache(preview_storage_key) WHERE preview_storage_key IS NOT NULL;
