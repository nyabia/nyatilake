WITH delivered AS (
    UPDATE outbox SET delivered_at = statement_timestamp()
    WHERE id = ANY($1) AND delivered_at IS NULL
    RETURNING object_id, event_type, created_at, payload
), interactions AS (
    SELECT object_id AS target, created_at
    FROM delivered
    WHERE event_type = 'reaction.changed' AND payload->'reaction_active' = 'true'::jsonb
    UNION ALL
    SELECT target, d.created_at
    FROM delivered d
    JOIN notes n ON n.id = d.object_id
    CROSS JOIN LATERAL (VALUES (n.reply_to), (n.renote_of)) AS targets(target)
    WHERE d.event_type = 'note.created' AND target IS NOT NULL
), latest AS (
    SELECT target, max(created_at) AS interacted_at
    FROM interactions GROUP BY target
)
UPDATE notes n SET last_interacted_at = latest.interacted_at
FROM latest
WHERE n.id = latest.target AND n.deleted_at IS NULL
  AND (n.last_interacted_at IS NULL OR n.last_interacted_at < latest.interacted_at);
