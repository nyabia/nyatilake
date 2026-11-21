DROP VIEW misskey_media_restore_targets;
ALTER VIEW misskey_post_media_restore_targets RENAME TO misskey_media_restore_targets;
DROP TABLE misskey_profile_assets;
ALTER TABLE accounts DROP COLUMN avatar_media_id, DROP COLUMN banner_media_id;
