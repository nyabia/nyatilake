ALTER TABLE custom_emojis ADD COLUMN archive_override boolean NOT NULL DEFAULT false;
ALTER TABLE misskey_emoji_assets ADD COLUMN updated_at timestamptz;

CREATE VIEW misskey_public_emojis AS
SELECT e.name, coalesce(nullif(e.public_url,''),e.original_url) AS icon_url,
       coalesce(e.media_type,'image/png') AS mime, e.license, e.updated_at
FROM misskey_emoji_assets e
JOIN misskey_media_files f ON f.old_id=e.file_id AND f.original_url=e.original_url
JOIN misskey_media_origin o ON f.original_url=o.base_url || '/' || f.object_key
LEFT JOIN accounts a ON a.id=f.owner_id
WHERE e.host IS NULL AND NOT e.local_only AND NOT e.sensitive AND cardinality(e.allowed_roles)=0
  AND NOT f.linked AND NOT f.sensitive AND e.name ~ '^[A-Za-z0-9_]{1,100}$'
  AND f.object_key ~ '^[A-Za-z0-9_./-]+$' AND f.object_key !~ '(^|/)[.]{1,2}(/|$)'
  AND (f.old_owner IS NULL OR (a.id IS NOT NULL AND a.host IS NULL AND NOT a.is_suspended))
  AND (nullif(e.public_url,'') IS NULL OR e.public_url=f.original_url
       OR (e.public_url=f.webpublic_url AND f.webpublic_key ~ '^[A-Za-z0-9_./-]+$' AND f.webpublic_key !~ '(^|/)[.]{1,2}(/|$)' AND f.webpublic_url=o.base_url || '/' || f.webpublic_key)
       OR (e.public_url=f.thumbnail_url AND f.thumbnail_key ~ '^[A-Za-z0-9_./-]+$' AND f.thumbnail_key !~ '(^|/)[.]{1,2}(/|$)' AND f.thumbnail_url=o.base_url || '/' || f.thumbnail_key))
  AND NOT EXISTS (SELECT FROM custom_emojis c WHERE c.name=e.name AND c.archive_override);
