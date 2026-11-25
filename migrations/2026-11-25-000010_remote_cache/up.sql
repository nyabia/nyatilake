-- Managed read-through cache for sanitized remote imagery. Rows are keyed by
-- a length-delimited sha256 of (scope, source), so neither the peer URL nor
-- caller-private scope text lands in the database or an object key.
-- Every object is pre-staged in emoji_object_cleanup before its write (the
-- drain there deletes any due key, no prefix predicate), and publishing
-- deletes the marker while staging the replaced key, so a crash at any
-- point leaves a due marker, not a permanent orphan.
CREATE TABLE remote_cache (
    id TEXT PRIMARY KEY,
    storage_key TEXT NOT NULL,
    mime TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes BETWEEN 1 AND 16777216),
    stored_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    refresh_after TIMESTAMPTZ NOT NULL
);
CREATE INDEX remote_cache_expiry ON remote_cache(refresh_after);
CREATE INDEX remote_cache_lru ON remote_cache(stored_at);
