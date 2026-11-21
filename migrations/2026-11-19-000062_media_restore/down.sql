DROP VIEW misskey_media_restore_targets;
DROP TABLE misskey_media_origin;
ALTER TABLE misskey_emoji_assets DROP COLUMN restore_started;
ALTER TABLE misskey_note_attachments DROP COLUMN restore_started, DROP COLUMN media_id;
