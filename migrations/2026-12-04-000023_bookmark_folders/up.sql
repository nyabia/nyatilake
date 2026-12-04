CREATE TABLE bookmark_folders (
    account_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    id text NOT NULL DEFAULT uuidv7()::text,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 48),
    PRIMARY KEY (account_id, id),
    UNIQUE (account_id, name)
);

CREATE TABLE bookmark_memberships (
    account_id text NOT NULL,
    folder_id text NOT NULL,
    note_id text NOT NULL,
    PRIMARY KEY (account_id, folder_id, note_id),
    FOREIGN KEY (account_id, folder_id) REFERENCES bookmark_folders(account_id, id) ON DELETE CASCADE,
    FOREIGN KEY (account_id, note_id) REFERENCES bookmarks(account_id, note_id) ON DELETE CASCADE
);
CREATE INDEX bookmark_memberships_note ON bookmark_memberships(account_id, note_id);

-- One recent removal per account, not a history of removed bookmarks.
CREATE TABLE bookmark_undo (
    account_id text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    token text NOT NULL,
    note_id text NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    saved_id text NOT NULL,
    folder_ids text[] NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT (now() + interval '12 seconds')
);
CREATE INDEX bookmark_undo_expiry ON bookmark_undo(expires_at);
