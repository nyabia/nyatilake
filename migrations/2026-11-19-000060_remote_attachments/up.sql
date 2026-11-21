CREATE TABLE remote_attachments (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    note_id TEXT NOT NULL REFERENCES notes(id),
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 4),
    source_url TEXT,
    alt TEXT NOT NULL,
    cache_reserved_at TIMESTAMPTZ,
    UNIQUE (note_id, position)
);
CREATE INDEX remote_attachments_cached ON remote_attachments(cache_reserved_at) WHERE cache_reserved_at IS NOT NULL;
CREATE INDEX remote_attachments_removed ON remote_attachments(id) WHERE source_url IS NULL;

CREATE FUNCTION capture_remote_attachments(note TEXT, object JSONB) RETURNS void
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

SELECT capture_remote_attachments(o.note_id, o.raw_json)
FROM federation_objects o JOIN notes n ON n.id = o.note_id
WHERE n.deleted_at IS NULL AND o.raw_json ? 'attachment';
