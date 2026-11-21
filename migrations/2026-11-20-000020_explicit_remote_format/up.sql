WITH remote_sources AS (
    SELECT n.id, n.text, CASE
        WHEN jsonb_typeof(o.raw_json -> 'source') = 'object' AND (o.raw_json -> 'source') ? 'mediaType'
            THEN o.raw_json -> 'source'
        ELSE o.raw_json
    END AS source
    FROM notes n
    JOIN accounts a ON a.id = n.author_id AND a.host IS NOT NULL
    LEFT JOIN federation_objects o ON o.note_id = n.id AND o.actor_id = n.author_id
), formats AS (
    SELECT id, COALESCE(
        source ->> 'mediaType' = 'text/x.misskeymarkdown'
        AND jsonb_typeof(source -> 'content') = 'string'
        AND (text = source ->> 'content' OR starts_with(text, (source ->> 'content') || E'\n\n')),
        false
    ) AS is_mfm
    FROM remote_sources
)
UPDATE notes n SET is_mfm = f.is_mfm
FROM formats f WHERE f.id = n.id AND n.is_mfm IS DISTINCT FROM f.is_mfm;
