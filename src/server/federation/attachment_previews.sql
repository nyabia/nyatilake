WITH files AS MATERIALIZED (
    SELECT id, note_id, position, alt, declared_mime, imported_sensitive
    FROM remote_attachments
    WHERE note_id = ANY($1) AND source_url IS NOT NULL
), snapshots AS MATERIALIZED (
    SELECT n.id, n.visibility IN ('followers', 'specified') AS restricted,
        COALESCE(o.raw_json->'sensitive' <> 'false'::jsonb, false) AS sensitive,
        o.raw_json->'attachment' AS attachments
    FROM notes n JOIN federation_objects o ON o.note_id = n.id
    WHERE n.id IN (SELECT note_id FROM files) AND n.deleted_at IS NULL
)
SELECT f.id, f.note_id, f.alt, f.declared_mime, n.restricted,
    (n.sensitive OR COALESCE(a.item->'sensitive' <> 'false'::jsonb, false) OR f.imported_sensitive IS TRUE) AS sensitive,
    CASE WHEN f.imported_sensitive IS NULL AND f.declared_mime LIKE 'image/%'
            AND (jsonb_typeof(n.attachments) = 'array' OR f.position = 1)
            AND octet_length(hash.value) BETWEEN 6 AND 166
        THEN hash.value END AS blurhash
FROM files f JOIN snapshots n ON n.id = f.note_id
CROSS JOIN LATERAL (SELECT CASE jsonb_typeof(n.attachments)
    WHEN 'array' THEN n.attachments->(f.position - 1) ELSE n.attachments END AS item
) a
CROSS JOIN LATERAL (SELECT CASE
    WHEN a.item ? 'blurhash' AND a.item ? 'http://joinmastodon.org/ns#blurhash' THEN NULL
    ELSE COALESCE(a.item->'blurhash', a.item->'http://joinmastodon.org/ns#blurhash') END AS value
) encoded
CROSS JOIN LATERAL (SELECT CASE WHEN jsonb_typeof(encoded.value) = 'string'
    THEN encoded.value #>> '{}' END AS value
) hash
ORDER BY f.note_id, f.position;
