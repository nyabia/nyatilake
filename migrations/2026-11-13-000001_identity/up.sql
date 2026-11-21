ALTER TABLE accounts ADD COLUMN host TEXT;
ALTER TABLE accounts ADD COLUMN is_suspended BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE accounts ADD COLUMN is_bot BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE accounts DROP CONSTRAINT accounts_username_key;
ALTER TABLE accounts DROP CONSTRAINT accounts_username_check;
ALTER TABLE accounts ADD CONSTRAINT accounts_local_username_check
    CHECK (host IS NOT NULL OR username ~ '^[a-z0-9_]{1,32}$');
ALTER TABLE accounts ADD CONSTRAINT accounts_remote_identity_check
    CHECK (host IS NULL OR (length(host) BETWEEN 1 AND 253 AND length(username) BETWEEN 1 AND 256 AND NOT is_admin));
CREATE UNIQUE INDEX accounts_local_username_idx ON accounts(username) WHERE host IS NULL;
CREATE UNIQUE INDEX accounts_remote_username_idx ON accounts(username, host) WHERE host IS NOT NULL;
CREATE TABLE note_mentions (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    PRIMARY KEY (note_id, account_id)
);
CREATE INDEX note_mentions_account_idx ON note_mentions(account_id, note_id);
CREATE TABLE blocks (
    blocker_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    blocked_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (blocker_id, blocked_id),
    CHECK (blocker_id <> blocked_id)
);
CREATE INDEX blocks_target_idx ON blocks(blocked_id, blocker_id);
CREATE TABLE mutes (
    muter_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    muted_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (muter_id, muted_id),
    CHECK (muter_id <> muted_id)
);
