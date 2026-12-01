CREATE OR REPLACE FUNCTION capture_remote_attachments(note text, object jsonb) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO remote_attachments AS r (note_id,position,source_url,alt,declared_mime)
    SELECT note, a.position, selected.href, left(coalesce(a.item->>'name',''),2000), selected.mime
    FROM jsonb_array_elements(CASE jsonb_typeof(object->'attachment')
        WHEN 'array' THEN object->'attachment' WHEN 'object' THEN jsonb_build_array(object->'attachment')
        ELSE '[]'::jsonb END) WITH ORDINALITY AS a(item,position)
    CROSS JOIN LATERAL (
        SELECT href,CASE WHEN mime='video/x-m4v' THEN 'video/mp4' ELSE mime END AS mime FROM (
            SELECT CASE jsonb_typeof(v) WHEN 'string' THEN v#>>'{}' WHEN 'object' THEN v->>'href' END AS href,
                lower(btrim(split_part(coalesce(v->>'mediaType',a.item->>'mediaType',
                    CASE a.item->>'type' WHEN 'Image' THEN 'image/*' WHEN 'Audio' THEN 'audio/*' WHEN 'Video' THEN 'video/*' END),';',1))) AS mime,
                ordinal
            FROM jsonb_array_elements(CASE jsonb_typeof(a.item->'url')
                WHEN 'array' THEN a.item->'url' ELSE jsonb_build_array(a.item->'url') END)
                WITH ORDINALITY u(v,ordinal) WHERE ordinal<=4
        ) links WHERE href ~ '^https?://' AND length(href)<=2048 AND mime IN
            ('image/*','audio/*','video/*','image/jpeg','image/webp','image/png','image/apng','image/gif',
             'audio/ogg','audio/opus','audio/mpeg','audio/mp3','application/ogg','video/webm','video/mp4','video/x-m4v',
             'video/quicktime','video/x-matroska','video/matroska','application/x-matroska')
        ORDER BY ordinal LIMIT 1
    ) selected
    WHERE a.position<=4 AND a.item->>'type' IN ('Document','Image','Audio','Video')
    ON CONFLICT(note_id,position) DO UPDATE SET declared_mime=excluded.declared_mime
      WHERE r.source_url=excluded.source_url AND r.declared_mime IS DISTINCT FROM excluded.declared_mime;
$$;

-- Revisit only verified, live AP snapshots containing the newly accepted MIME.
-- Capture preserves positions and never replaces a revoked or different URL.
SELECT capture_remote_attachments(o.note_id, o.raw_json)
FROM federation_objects o JOIN notes n ON n.id=o.note_id JOIN accounts a ON a.id=n.author_id
WHERE n.deleted_at IS NULL AND n.misskey_id IS NULL AND a.host IS NOT NULL AND o.actor_id=n.author_id
  AND (o.raw_json @? '$.attachment[*].mediaType ? (@ like_regex "^[[:space:]]*video/x-m4v[[:space:]]*(;|$)" flag "i")'
    OR o.raw_json @? '$.attachment[*].url[*].mediaType ? (@ like_regex "^[[:space:]]*video/x-m4v[[:space:]]*(;|$)" flag "i")');
