ANALYZE pg_temp.peer_cleanup_targets;
CREATE TEMP VIEW retire_accounts AS SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'account';
CREATE TEMP VIEW retire_notes AS SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'note';
CREATE TEMP VIEW retire_peer AS SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'peer';
CREATE TEMP TABLE peer_cleanup_keys (key text PRIMARY KEY) ON COMMIT DROP;

-- Sever edges, never recursively delete descendants. An inherited followers
-- audience must not become the surviving author's (different) follower set.
UPDATE notes SET reply_to = NULL, version = version + 1 WHERE reply_to IN (SELECT id FROM pg_temp.retire_notes)
    AND id NOT IN (SELECT id FROM pg_temp.retire_notes);
UPDATE notes SET renote_of = NULL, deleted_at = CASE WHEN pure_renote THEN coalesce(deleted_at, now()) ELSE deleted_at END,
    pure_renote = false, version = version + 1
WHERE renote_of IN (SELECT id FROM pg_temp.retire_notes) AND id NOT IN (SELECT id FROM pg_temp.retire_notes);
UPDATE notes SET visibility = CASE WHEN visibility = 'followers' THEN 'specified' ELSE visibility END,
    reply_recipient_ids = CASE WHEN visibility = 'followers' THEN NULL ELSE reply_recipient_ids END,
    audience_id = author_id, version = version + 1
WHERE audience_id IN (SELECT id FROM pg_temp.retire_accounts) AND author_id NOT IN (SELECT id FROM pg_temp.retire_accounts);
UPDATE notes SET reply_recipient_ids = ARRAY(SELECT u FROM unnest(reply_recipient_ids) u WHERE u NOT IN (SELECT id FROM pg_temp.retire_accounts))
WHERE reply_recipient_ids && ARRAY(SELECT id FROM pg_temp.retire_accounts) AND id NOT IN (SELECT id FROM pg_temp.retire_notes);

DELETE FROM note_redrafts WHERE replacement_id IN (SELECT id FROM pg_temp.retire_notes);
DELETE FROM notifications WHERE actor_id IN (SELECT id FROM pg_temp.retire_accounts) OR account_id IN (SELECT id FROM pg_temp.retire_accounts)
    OR note_id IN (SELECT id FROM pg_temp.retire_notes);
DELETE FROM reactions WHERE note_id IN (SELECT id FROM pg_temp.retire_notes) OR account_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_reactions WHERE note_id IN (SELECT id FROM pg_temp.retire_notes) OR actor_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_local_reactions WHERE note_id IN (SELECT id FROM pg_temp.retire_notes) OR account_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_object_recipients WHERE note_id IN (SELECT id FROM pg_temp.retire_notes) OR account_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM note_poll_votes WHERE account_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_follows WHERE follower_id IN (SELECT id FROM pg_temp.retire_accounts) OR followee_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_receipts WHERE actor_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM member_actions WHERE actor_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM federation_deliveries WHERE id IN (SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'delivery');
DELETE FROM federation_objects WHERE note_id IN (SELECT id FROM pg_temp.retire_notes) OR actor_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM misskey_deferred_notes WHERE source_id IN (SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'deferred');
DELETE FROM remote_attachments WHERE note_id IN (SELECT id FROM pg_temp.retire_notes);

DELETE FROM federation_parent_lookups WHERE federation_peer_uri_authority(parent_uri) = (SELECT id FROM pg_temp.retire_peer);
UPDATE federation_parent_lookups l SET child_id = (
    SELECT min(note_id) FROM federation_pending_replies p WHERE p.parent_uri = l.parent_uri AND p.note_id NOT IN (SELECT id FROM pg_temp.retire_notes)
) WHERE child_id IN (SELECT id FROM pg_temp.retire_notes) AND EXISTS (
    SELECT FROM federation_pending_replies p WHERE p.parent_uri = l.parent_uri AND p.note_id NOT IN (SELECT id FROM pg_temp.retire_notes));
DELETE FROM federation_parent_lookups WHERE child_id IN (SELECT id FROM pg_temp.retire_notes);

-- Keep immutable bytes and metadata referenced by a surviving note/profile;
-- only exclusively owned native rows and cache IDs are candidates for GC.
WITH gone AS (DELETE FROM media WHERE id IN (SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'native')
    RETURNING storage_key, preview_storage_key)
INSERT INTO pg_temp.peer_cleanup_keys SELECT k FROM gone CROSS JOIN LATERAL (VALUES(storage_key), (preview_storage_key)) AS keys(k)
WHERE starts_with(k, 'attachments/') ON CONFLICT DO NOTHING;
UPDATE media m SET owner_id = coalesce((SELECT author_id FROM notes WHERE id = m.note_id AND id NOT IN (SELECT id FROM pg_temp.retire_notes)),
    (SELECT min(a.id) FROM accounts a WHERE (a.avatar_media_id = m.id OR a.banner_media_id = m.id) AND a.id NOT IN (SELECT id FROM pg_temp.retire_accounts)))
WHERE owner_id IN (SELECT id FROM pg_temp.retire_accounts);
UPDATE media SET note_id = NULL WHERE note_id IN (SELECT id FROM pg_temp.retire_notes);
-- The remote_cache_retire_preview trigger queues deleted companions.
WITH gone AS (DELETE FROM remote_cache WHERE id IN (SELECT id FROM pg_temp.peer_cleanup_targets WHERE kind = 'cache') RETURNING storage_key)
INSERT INTO pg_temp.peer_cleanup_keys SELECT storage_key FROM gone WHERE starts_with(storage_key, 'remote-cache/') ON CONFLICT DO NOTHING;
DELETE FROM remote_cache_peers WHERE authority = (SELECT id FROM pg_temp.retire_peer);
DELETE FROM federation_site_profiles WHERE retirement_peer_host(host) = (SELECT id FROM pg_temp.retire_peer);
DELETE FROM known_remote_emoji_licenses WHERE retirement_peer_host(split_part(page_key, '/', 1)) = (SELECT id FROM pg_temp.retire_peer);
DELETE FROM remote_reaction_emojis WHERE retirement_peer_host(trim(trailing ':' from split_part(reaction_key, '@', 2))) = (SELECT id FROM pg_temp.retire_peer);
DELETE FROM misskey_emoji_assets WHERE retirement_peer_host(host) = (SELECT id FROM pg_temp.retire_peer);
DELETE FROM notes WHERE id IN (SELECT id FROM pg_temp.retire_notes);
DELETE FROM misskey_profile_assets WHERE account_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM misskey_media_files f WHERE owner_id IN (SELECT id FROM pg_temp.retire_accounts)
    AND NOT EXISTS (SELECT FROM misskey_note_attachments WHERE file_id = f.old_id)
    AND NOT EXISTS (SELECT FROM misskey_profile_assets WHERE file_id = f.old_id)
    AND NOT EXISTS (SELECT FROM misskey_emoji_assets WHERE file_id = f.old_id);
UPDATE misskey_media_files SET owner_id = NULL, old_owner = NULL WHERE owner_id IN (SELECT id FROM pg_temp.retire_accounts);
DELETE FROM accounts WHERE id IN (SELECT id FROM pg_temp.retire_accounts);

-- The storage drainer runs after commit. Never queue a key still in use,
-- including a surviving preview, local emoji, or imported original.
INSERT INTO emoji_object_cleanup(storage_key)
SELECT key FROM pg_temp.peer_cleanup_keys k WHERE NOT EXISTS (SELECT FROM remote_cache WHERE k.key IN (storage_key, preview_storage_key))
    AND NOT EXISTS (SELECT FROM media WHERE storage_key = k.key OR preview_storage_key = k.key)
    AND NOT EXISTS (SELECT FROM custom_emojis WHERE storage_key = k.key)
    AND NOT EXISTS (SELECT FROM misskey_media_files WHERE k.key IN (object_key, thumbnail_key, webpublic_key))
ON CONFLICT DO NOTHING;
DROP VIEW pg_temp.retire_accounts, pg_temp.retire_notes, pg_temp.retire_peer;
DROP TABLE pg_temp.peer_cleanup_keys, pg_temp.peer_cleanup_targets;
