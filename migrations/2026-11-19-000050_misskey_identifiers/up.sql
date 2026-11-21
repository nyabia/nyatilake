ALTER TABLE federation_local_keys
    ADD COLUMN misskey_id TEXT UNIQUE CHECK (misskey_id ~ '^[A-Za-z0-9_-]{1,128}$'),
    ADD COLUMN misskey_key_suffix TEXT,
    ADD CHECK ((misskey_id IS NULL AND misskey_key_suffix IS NULL) OR
               (misskey_id IS NOT NULL AND misskey_key_suffix IS NOT NULL AND misskey_key_suffix IN ('#main-key', '/publickey')));
ALTER TABLE notes ADD COLUMN misskey_id TEXT UNIQUE CHECK (misskey_id ~ '^[A-Za-z0-9_-]{1,128}$');
CREATE UNIQUE INDEX notes_public_path ON notes (COALESCE(misskey_id, id));
