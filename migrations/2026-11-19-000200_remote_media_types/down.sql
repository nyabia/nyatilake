CREATE OR REPLACE FUNCTION capture_remote_attachments(note TEXT, object JSONB) RETURNS void
LANGUAGE SQL AS $$
    INSERT INTO remote_attachments (note_id, position, source_url, alt)
    SELECT note, position, source, left(COALESCE(item->>'name', ''), 2000)
    FROM jsonb_array_elements(
        CASE jsonb_typeof(object->'attachment')
            WHEN 'array' THEN object->'attachment'
            WHEN 'object' THEN jsonb_build_array(object->'attachment')
            ELSE '[]'::jsonb END
    ) WITH ORDINALITY AS a(item, position)
    CROSS JOIN LATERAL (
        SELECT CASE jsonb_typeof(item->'url')
            WHEN 'string' THEN item->>'url'
            WHEN 'object' THEN item->'url'->>'href'
        END AS source
    ) AS link
    WHERE position <= 4 AND item->>'type' IN ('Document','Image')
      AND (lower(split_part(item->>'mediaType', ';', 1)) IN ('image/jpeg','image/png','image/webp')
           OR (item->>'type' = 'Image' AND item->>'mediaType' IS NULL))
      AND source ~ '^https?://' AND length(source) <= 2048
    ON CONFLICT (note_id, position) DO NOTHING;
$$;

WITH removed AS (
    DELETE FROM remote_attachments
    WHERE declared_mime NOT IN ('image/*','image/jpeg','image/png','image/webp')
       OR (cache_reserved_at IS NOT NULL AND cached_mime IS DISTINCT FROM 'image/webp')
    RETURNING id, cache_reserved_at
)
INSERT INTO outbox(id,event_type,object_id,object_version,payload)
SELECT gen_random_uuid()::text, 'media.delete', id, 1,
       jsonb_build_object('storage_key','remote-attachments/' || id || '.webp')
FROM removed WHERE cache_reserved_at IS NOT NULL;
ALTER TABLE remote_attachments DROP COLUMN declared_mime, DROP COLUMN cached_mime, DROP COLUMN cache_bytes;
