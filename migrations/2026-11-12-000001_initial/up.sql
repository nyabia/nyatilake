CREATE TABLE accounts (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    bio TEXT NOT NULL DEFAULT '',
    password_hash TEXT NOT NULL,
    is_admin BOOLEAN NOT NULL DEFAULT FALSE,
    display_mode TEXT NOT NULL DEFAULT 'single' CHECK (display_mode IN ('single', 'deck')),
    media_quota_bytes BIGINT CHECK (media_quota_bytes IS NULL OR media_quota_bytes >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (username ~ '^[a-z0-9_]{1,32}$')
);
CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX sessions_account_idx ON sessions(account_id);
CREATE INDEX sessions_expiry_idx ON sessions(expires_at);
CREATE TABLE follows (
    follower_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    followee_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (follower_id, followee_id),
    CHECK (follower_id <> followee_id)
);
CREATE INDEX follows_followee_idx ON follows(followee_id, follower_id);
CREATE TABLE notes (
    id TEXT PRIMARY KEY,
    author_id TEXT NOT NULL REFERENCES accounts(id),
    audience_id TEXT NOT NULL REFERENCES accounts(id),
    text TEXT NOT NULL,
    cw TEXT,
    visibility TEXT NOT NULL CHECK (visibility IN ('public', 'home', 'followers')),
    reply_to TEXT REFERENCES notes(id),
    request_id TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    version BIGINT NOT NULL DEFAULT 1,
    UNIQUE(author_id, request_id),
    CHECK (char_length(text) <= 5000)
);
CREATE INDEX notes_author_page_idx ON notes(author_id, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX notes_local_page_idx ON notes(id DESC) WHERE deleted_at IS NULL AND visibility = 'public';
CREATE INDEX notes_reply_idx ON notes(reply_to, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX notes_deleted_idx ON notes(id) WHERE deleted_at IS NOT NULL;
CREATE TABLE media (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES accounts(id),
    storage_key TEXT NOT NULL UNIQUE,
    mime_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes > 0),
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    alt TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    note_id TEXT REFERENCES notes(id)
);
CREATE INDEX media_owner_idx ON media(owner_id);
CREATE INDEX media_note_idx ON media(note_id);
CREATE INDEX media_unclaimed_idx ON media(created_at) WHERE note_id IS NULL;
CREATE TABLE reactions (
    note_id TEXT NOT NULL REFERENCES notes(id),
    account_id TEXT NOT NULL REFERENCES accounts(id),
    emoji TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY(note_id, account_id)
);
CREATE TABLE notifications (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    actor_id TEXT NOT NULL REFERENCES accounts(id),
    kind TEXT NOT NULL,
    note_id TEXT REFERENCES notes(id),
    detail TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at TIMESTAMPTZ,
    UNIQUE(account_id, actor_id, kind, note_id)
);
CREATE INDEX notifications_account_page_idx ON notifications(account_id, id DESC);
CREATE TABLE outbox (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    object_id TEXT NOT NULL,
    object_version BIGINT NOT NULL,
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    delivered_at TIMESTAMPTZ
);
CREATE INDEX outbox_pending_idx ON outbox(id) WHERE delivered_at IS NULL;
CREATE INDEX outbox_delivered_idx ON outbox(delivered_at, id) WHERE delivered_at IS NOT NULL;
