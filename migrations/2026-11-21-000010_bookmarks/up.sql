CREATE TABLE bookmarks (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    saved_id TEXT NOT NULL DEFAULT uuidv7()::text,
    PRIMARY KEY (account_id, note_id),
    UNIQUE (account_id, saved_id)
);
