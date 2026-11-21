ALTER TABLE misskey_note_attachments
    ADD COLUMN media_id text NOT NULL DEFAULT gen_random_uuid()::text UNIQUE,
    ADD COLUMN restore_started timestamptz;
ALTER TABLE misskey_emoji_assets ADD COLUMN restore_started timestamptz;
CREATE INDEX misskey_note_attachments_restoring ON misskey_note_attachments(restore_started) WHERE restore_started IS NOT NULL;
CREATE INDEX misskey_emoji_assets_restoring ON misskey_emoji_assets(restore_started) WHERE restore_started IS NOT NULL;

CREATE TABLE misskey_media_origin (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    base_url text NOT NULL
);

CREATE VIEW misskey_media_restore_targets AS
SELECT 'attachment'::text AS kind, a.media_id AS target_id, f.old_id, f.object_key, f.media_type,
       f.size_bytes, f.md5, n.id AS note_id, n.author_id AS owner_id, coalesce(f.alt,'') AS alt,
       NULL::text AS shortcode
FROM misskey_note_attachments a JOIN misskey_media_files f ON f.old_id=a.file_id
JOIN notes n ON n.id=a.note_id AND n.author_id=f.owner_id
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
WHERE NOT f.sensitive AND NOT f.linked AND n.deleted_at IS NULL
  AND f.media_type IN ('image/png','image/jpeg','image/webp') AND f.object_key IS NOT NULL
  AND f.md5 IS NOT NULL AND f.size_bytes>0 AND NOT EXISTS (SELECT FROM media m WHERE m.id=a.media_id)
UNION ALL
SELECT 'emoji', e.old_id, f.old_id, f.object_key, f.media_type, f.size_bytes, f.md5,
       NULL, NULL, '', e.name
FROM misskey_emoji_assets e JOIN misskey_media_files f ON f.old_id=e.file_id
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
WHERE e.host IS NULL AND NOT e.sensitive AND NOT e.local_only AND cardinality(e.allowed_roles)=0
  AND e.name ~ '^[A-Za-z0-9_]{1,100}$' AND NOT f.sensitive AND NOT f.linked
  AND (e.media_type IS NULL OR e.media_type=f.media_type)
  AND f.media_type IN ('image/png','image/jpeg','image/webp') AND f.object_key IS NOT NULL
  AND f.md5 IS NOT NULL AND f.size_bytes>0 AND NOT EXISTS (SELECT FROM custom_emojis c WHERE c.name=e.name);
