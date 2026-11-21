DROP INDEX notes_public_path;
ALTER TABLE notes DROP COLUMN misskey_id;
ALTER TABLE federation_local_keys DROP COLUMN misskey_key_suffix, DROP COLUMN misskey_id;
