-- Reconstruct pre-provenance IDs only for sources still evidenced by a peer.
-- CDN address alone does not establish ownership.
WITH sources(scope, source) AS (
    SELECT 'attachments/' || a.id, a.source_url FROM remote_attachments a WHERE a.note_id IN (SELECT id FROM notes_here)
    UNION ALL
    SELECT 'avatar-decoration/' || a.account_id, a.version FROM avatar_decoration_refresh a WHERE a.account_id IN (SELECT id FROM accounts_here)
    UNION ALL
    SELECT 'profile/' || a.account_id, item->>'url' FROM federation_actors a
    CROSS JOIN LATERAL (VALUES (a.raw_json->'icon'), (a.raw_json->'image')) AS slot(v)
    CROSS JOIN LATERAL jsonb_array_elements(CASE jsonb_typeof(v) WHEN 'array' THEN v ELSE jsonb_build_array(v) END) item
    WHERE a.account_id IN (SELECT id FROM accounts_here)
    UNION ALL
    SELECT 'name/' || s.account_id, s.icon_url FROM known_remote_emoji_sources s
    WHERE s.source_rank = 3 AND s.account_id IN (SELECT id FROM accounts_here)
    UNION ALL
    SELECT 'note/' || o.note_id, s.icon_url FROM known_remote_emoji_sources s JOIN federation_objects o ON o.object_uri = s.source_id
    WHERE s.source_rank = 2 AND o.note_id IN (SELECT id FROM notes_here)
    UNION ALL
    SELECT 'reaction/' || e.icon_id, e.icon_url FROM remote_reaction_emojis e
    WHERE retirement_peer_host(trim(trailing ':' from split_part(e.reaction_key, '@', 2))) = $1
    UNION ALL
    SELECT 'known-remote/' || k.page_key, k.icon_url FROM known_remote_emojis k WHERE retirement_peer_host(k.host) = $1
    UNION ALL
    SELECT 'site-icons', s.icon_source FROM federation_site_profiles s WHERE retirement_peer_host(s.host) = $1
    UNION ALL
    SELECT 'site-icons/' || s.host, encode(sha256(s.icon), 'hex') FROM federation_site_profiles s WHERE retirement_peer_host(s.host) = $1
)
SELECT retirement_cache_id(scope, source) AS id FROM sources WHERE source IS NOT NULL
