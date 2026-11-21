ALTER TABLE media
    ALTER COLUMN width DROP NOT NULL,
    ALTER COLUMN height DROP NOT NULL,
    ADD COLUMN sensitive boolean NOT NULL DEFAULT false;
ALTER TABLE custom_emojis ADD COLUMN mime_type text NOT NULL DEFAULT 'image/webp';
CREATE OR REPLACE VIEW misskey_media_restore_targets AS
SELECT 'attachment'::text AS kind, a.media_id AS target_id, f.old_id, f.object_key, coalesce(f.media_type,'application/octet-stream') AS media_type,
       f.size_bytes, f.md5, n.id AS note_id, n.author_id AS owner_id, coalesce(f.alt,'') AS alt,
       NULL::text AS shortcode
FROM misskey_note_attachments a JOIN misskey_media_files f ON f.old_id=a.file_id
JOIN notes n ON n.id=a.note_id AND n.author_id=f.owner_id
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
WHERE NOT f.linked AND n.deleted_at IS NULL
  AND f.object_key IS NOT NULL
  AND f.md5 IS NOT NULL AND f.size_bytes>0 AND NOT EXISTS (SELECT FROM media m WHERE m.id=a.media_id)
UNION ALL
SELECT 'emoji', e.old_id, f.old_id, f.object_key, f.media_type, f.size_bytes, f.md5,
       NULL, NULL, '', e.name
FROM misskey_emoji_assets e JOIN misskey_media_files f ON f.old_id=e.file_id
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
WHERE e.host IS NULL AND NOT e.sensitive AND NOT e.local_only AND cardinality(e.allowed_roles)=0
  AND e.name ~ '^[A-Za-z0-9_]{1,100}$' AND NOT f.sensitive AND NOT f.linked
  AND f.media_type IN ('image/png','image/apng','image/gif','image/jpeg','image/webp') AND f.object_key IS NOT NULL
  AND f.md5 IS NOT NULL AND f.size_bytes>0 AND NOT EXISTS (SELECT FROM custom_emojis c WHERE c.name=e.name);
