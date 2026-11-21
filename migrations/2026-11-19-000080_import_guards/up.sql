ALTER TABLE accounts DROP CONSTRAINT accounts_local_username_check,
    ADD CONSTRAINT accounts_local_username_check CHECK (
        host IS NOT NULL OR username ~ '^[a-z0-9_]{1,32}$'
        OR (length(username) <= 128 AND username ~ '^[a-z0-9_]+([.][a-z0-9_]+)+$')
    );
ALTER TABLE notes DROP CONSTRAINT notes_text_check,
    ADD CONSTRAINT notes_text_check CHECK (misskey_id IS NOT NULL OR char_length(text) <= 5000);
ALTER TABLE federation_actors ALTER COLUMN public_key_id DROP NOT NULL,
    ALTER COLUMN public_key DROP NOT NULL,
    ADD CHECK ((public_key IS NULL) = (public_key_id IS NULL));
CREATE TABLE account_follow_policies (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    approval_required BOOLEAN NOT NULL,
    public_followers BOOLEAN NOT NULL
);
ALTER TABLE site_settings ADD COLUMN guest_content TEXT NOT NULL DEFAULT 'public'
    CHECK (guest_content IN ('public','local','none'));
CREATE TABLE misskey_deferred_notes (
    source_id TEXT PRIMARY KEY,
    reason TEXT NOT NULL,
    source_note JSONB NOT NULL
);
ALTER TABLE notes ADD COLUMN renote_of TEXT REFERENCES notes(id),
    ADD COLUMN pure_renote BOOLEAN NOT NULL DEFAULT false,
    ADD CHECK (NOT pure_renote OR renote_of IS NOT NULL);
CREATE TABLE misskey_reply_references (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    source_parent_id TEXT NOT NULL
);
CREATE TABLE misskey_note_recipients (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    PRIMARY KEY(note_id, account_id)
);
