-- Keep the publication hot path independent of the number of live cache rows.
LOCK TABLE remote_cache IN SHARE ROW EXCLUSIVE MODE;
CREATE TABLE remote_cache_usage (
    site_icon boolean PRIMARY KEY,
    objects bigint NOT NULL DEFAULT 0 CHECK (objects >= 0),
    bytes bigint NOT NULL DEFAULT 0 CHECK (bytes >= 0)
);
INSERT INTO remote_cache_usage(site_icon) VALUES (false), (true);

CREATE FUNCTION remote_cache_is_icon(key text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT starts_with(key, 'remote-cache/public/site-icons/')
$$;

UPDATE remote_cache_usage u SET objects = totals.objects, bytes = totals.bytes FROM (
    SELECT remote_cache_is_icon(storage_key) AS site_icon,
           count(*) + count(preview_storage_key) AS objects,
           sum(size_bytes + coalesce(preview_size_bytes, 0)) AS bytes
    FROM remote_cache GROUP BY 1
) totals WHERE u.site_icon = totals.site_icon;

-- Statement transitions include legacy replacements, peer retirement and expiry.
CREATE FUNCTION remote_cache_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        UPDATE remote_cache_usage SET objects = 0, bytes = 0;
    END IF;
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        UPDATE remote_cache_usage u SET objects = u.objects - d.objects, bytes = u.bytes - d.bytes
        FROM (SELECT remote_cache_is_icon(storage_key) AS site_icon,
                     count(*) + count(preview_storage_key) AS objects,
                     sum(size_bytes + coalesce(preview_size_bytes, 0)) AS bytes
              FROM previous GROUP BY 1) d WHERE u.site_icon = d.site_icon;
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT') THEN
        UPDATE remote_cache_usage u SET objects = u.objects + d.objects, bytes = u.bytes + d.bytes
        FROM (SELECT remote_cache_is_icon(storage_key) AS site_icon,
                     count(*) + count(preview_storage_key) AS objects,
                     sum(size_bytes + coalesce(preview_size_bytes, 0)) AS bytes
              FROM current_rows GROUP BY 1) d WHERE u.site_icon = d.site_icon;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER remote_cache_added AFTER INSERT ON remote_cache
    REFERENCING NEW TABLE AS current_rows FOR EACH STATEMENT EXECUTE FUNCTION remote_cache_account();
CREATE TRIGGER remote_cache_removed AFTER DELETE ON remote_cache
    REFERENCING OLD TABLE AS previous FOR EACH STATEMENT EXECUTE FUNCTION remote_cache_account();
CREATE TRIGGER remote_cache_replaced AFTER UPDATE ON remote_cache
    REFERENCING OLD TABLE AS previous NEW TABLE AS current_rows FOR EACH STATEMENT EXECUTE FUNCTION remote_cache_account();
CREATE TRIGGER remote_cache_emptied AFTER TRUNCATE ON remote_cache
    FOR EACH STATEMENT EXECUTE FUNCTION remote_cache_account();

DROP INDEX remote_cache_lru;
CREATE INDEX remote_cache_oldest ON remote_cache(remote_cache_is_icon(storage_key), stored_at, id);
-- The existing preview retirement trigger checks both references before reclaiming.
CREATE INDEX remote_cache_viewer_key ON remote_cache(storage_key);
CREATE INDEX remote_cache_preview_key ON remote_cache(preview_storage_key) WHERE preview_storage_key IS NOT NULL;

CREATE FUNCTION remote_cache_trim(icons boolean, max_objects bigint, max_bytes bigint, keep_id text)
RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE
    excess_objects bigint;
    excess_bytes bigint;
    victim record;
    victims text[];
    retired bigint := 0;
BEGIN
    SELECT objects - max_objects, bytes - max_bytes INTO STRICT excess_objects, excess_bytes
    FROM remote_cache_usage WHERE site_icon = icons;
    WHILE excess_objects > 0 OR excess_bytes > 0 LOOP
        victims := '{}';
        FOR victim IN
            WITH expired AS MATERIALIZED (
                SELECT id, size_bytes, preview_size_bytes, refresh_after AS priority FROM remote_cache
                WHERE remote_cache_is_icon(storage_key) = icons AND id <> keep_id AND refresh_after <= now()
                ORDER BY refresh_after LIMIT 64
            )
            SELECT * FROM expired
            UNION ALL
            (SELECT id, size_bytes, preview_size_bytes, stored_at FROM remote_cache
             WHERE NOT EXISTS (SELECT FROM expired) AND remote_cache_is_icon(storage_key) = icons AND id <> keep_id
             ORDER BY stored_at, id LIMIT 64)
            ORDER BY priority, id
        LOOP
            victims := array_append(victims, victim.id);
            excess_objects := excess_objects - 1 - (victim.preview_size_bytes IS NOT NULL)::int;
            excess_bytes := excess_bytes - victim.size_bytes - coalesce(victim.preview_size_bytes, 0);
            EXIT WHEN excess_objects <= 0 AND excess_bytes <= 0;
        END LOOP;
        IF cardinality(victims) = 0 THEN
            RAISE EXCEPTION 'remote cache cannot fit the new entry';
        END IF;
        WITH gone AS (
            DELETE FROM remote_cache WHERE id = ANY(victims) RETURNING storage_key
        )
        INSERT INTO emoji_object_cleanup(storage_key) SELECT storage_key FROM gone
        ON CONFLICT (storage_key) DO UPDATE SET remove_after = EXCLUDED.remove_after;
        retired := retired + cardinality(victims);
    END LOOP;
    RETURN retired;
END $$;
