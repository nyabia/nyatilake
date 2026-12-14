native_here AS (
    SELECT m.id FROM media m WHERE m.owner_id IN (SELECT id FROM accounts_here)
      AND (m.note_id IS NULL OR m.note_id IN (SELECT id FROM notes_here))
      AND NOT EXISTS (SELECT FROM accounts a WHERE (a.avatar_media_id = m.id OR a.banner_media_id = m.id)
          AND a.id NOT IN (SELECT id FROM accounts_here))
), cache_here AS (
    SELECT c.id FROM remote_cache c WHERE (c.id IN (SELECT cache_id FROM remote_cache_peers WHERE authority = $1)
        OR (NOT EXISTS (SELECT FROM remote_cache_peers p WHERE p.cache_id = c.id) AND c.id IN (SELECT id FROM legacy_cache)))
      AND NOT EXISTS (SELECT FROM remote_cache_peers p WHERE p.cache_id = c.id AND p.authority <> $1)
      AND NOT EXISTS (SELECT FROM federation_site_profiles s WHERE s.icon_source IS NOT NULL
          AND retirement_peer_host(s.host) <> $1 AND retirement_cache_id('site-icons', s.icon_source) = c.id)
), deferred_here AS (
    SELECT source_id AS id FROM misskey_deferred_notes WHERE retirement_peer_host(source_note->>'userHost') = $1
), deliveries_here AS (
    SELECT id, delivered_at IS NULL AND failed_at IS NULL AS pending FROM federation_deliveries
    WHERE (delivered_at IS NULL AND failed_at IS NULL AND federation_peer_uri_authority(inbox_uri) = $1)
       OR actor_id IN (SELECT id FROM accounts_here)
)
