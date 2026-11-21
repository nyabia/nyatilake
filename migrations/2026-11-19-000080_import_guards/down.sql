DROP TABLE misskey_note_recipients, misskey_reply_references;
ALTER TABLE notes DROP COLUMN pure_renote, DROP COLUMN renote_of;
DROP TABLE misskey_deferred_notes;
ALTER TABLE site_settings DROP COLUMN guest_content;
DROP TABLE account_follow_policies;
ALTER TABLE federation_actors ALTER COLUMN public_key_id SET NOT NULL, ALTER COLUMN public_key SET NOT NULL,
    DROP CONSTRAINT federation_actors_check;
ALTER TABLE notes DROP CONSTRAINT notes_text_check,
    ADD CONSTRAINT notes_text_check CHECK (char_length(text) <= 5000);
ALTER TABLE accounts DROP CONSTRAINT accounts_local_username_check,
    ADD CONSTRAINT accounts_local_username_check CHECK (host IS NOT NULL OR username ~ '^[a-z0-9_]{1,32}$');
