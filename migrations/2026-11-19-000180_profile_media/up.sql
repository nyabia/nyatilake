ALTER TABLE accounts
    ADD COLUMN avatar_media_id text REFERENCES media(id) ON DELETE SET NULL,
    ADD COLUMN banner_media_id text REFERENCES media(id) ON DELETE SET NULL;
CREATE UNIQUE INDEX accounts_avatar_media ON accounts(avatar_media_id) WHERE avatar_media_id IS NOT NULL;
CREATE UNIQUE INDEX accounts_banner_media ON accounts(banner_media_id) WHERE banner_media_id IS NOT NULL;
CREATE TABLE misskey_profile_assets (
    account_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK(kind IN ('avatar','banner')),
    file_id text NOT NULL REFERENCES misskey_media_files(old_id),
    media_id text NOT NULL UNIQUE,
    source_url text,
    replaced boolean NOT NULL DEFAULT false,
    restore_started timestamptz,
    PRIMARY KEY(account_id,kind)
);
CREATE INDEX misskey_profile_assets_restoring ON misskey_profile_assets(restore_started) WHERE restore_started IS NOT NULL;
ALTER VIEW misskey_media_restore_targets RENAME TO misskey_post_media_restore_targets;
CREATE VIEW misskey_media_restore_targets AS
SELECT * FROM misskey_post_media_restore_targets
UNION ALL
SELECT p.kind,p.media_id,f.old_id,f.object_key,f.media_type,f.size_bytes,f.md5,
       NULL::text AS note_id,p.account_id,coalesce(f.alt,''),NULL::text AS shortcode
FROM misskey_profile_assets p JOIN accounts a ON a.id=p.account_id
JOIN misskey_media_files f ON f.old_id=p.file_id AND f.owner_id=p.account_id
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
WHERE NOT p.replaced AND a.host IS NULL AND NOT a.is_suspended
  AND (CASE p.kind WHEN 'avatar' THEN a.avatar_media_id ELSE a.banner_media_id END) IS NULL
  AND NOT f.linked AND NOT f.sensitive AND f.md5 IS NOT NULL AND f.size_bytes>0
  AND f.media_type IN ('image/png','image/apng','image/jpeg','image/gif','image/webp')
  AND NOT EXISTS(SELECT FROM media m WHERE m.id=p.media_id);
