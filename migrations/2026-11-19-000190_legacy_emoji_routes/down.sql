DROP VIEW misskey_public_emojis;
ALTER TABLE misskey_emoji_assets DROP COLUMN updated_at;
ALTER TABLE custom_emojis DROP COLUMN archive_override;
