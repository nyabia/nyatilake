-- Keys belong to local accounts; remote actors never receive a private key.
CREATE TABLE federation_local_keys (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    public_key TEXT NOT NULL,
    private_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE federation_actors (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    actor_uri TEXT NOT NULL UNIQUE,
    inbox_uri TEXT NOT NULL,
    shared_inbox_uri TEXT,
    public_key_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    fetched_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    raw_json JSONB NOT NULL
);
CREATE TABLE federation_objects (
    object_uri TEXT PRIMARY KEY,
    note_id TEXT NOT NULL UNIQUE REFERENCES notes(id),
    actor_id TEXT NOT NULL REFERENCES accounts(id),
    raw_json JSONB NOT NULL
);
CREATE TABLE federation_receipts (
    activity_uri TEXT PRIMARY KEY,
    actor_id TEXT NOT NULL REFERENCES accounts(id),
    digest TEXT NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX federation_receipts_expiry_idx ON federation_receipts(received_at);
CREATE TABLE federation_reactions (
    note_id TEXT NOT NULL REFERENCES notes(id),
    actor_id TEXT NOT NULL REFERENCES accounts(id),
    activity_uri TEXT NOT NULL UNIQUE,
    PRIMARY KEY(note_id, actor_id)
);
CREATE TABLE federation_follows (
    follower_id TEXT NOT NULL REFERENCES accounts(id),
    followee_id TEXT NOT NULL REFERENCES accounts(id),
    follow_uri TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (state IN ('pending', 'accepted')),
    PRIMARY KEY (follower_id, followee_id),
    CHECK (follower_id <> followee_id)
);
CREATE TABLE federation_deliveries (
    id TEXT PRIMARY KEY,
    sequence BIGSERIAL NOT NULL UNIQUE,
    activity_uri TEXT NOT NULL,
    actor_id TEXT NOT NULL REFERENCES accounts(id),
    inbox_uri TEXT NOT NULL,
    activity JSONB NOT NULL,
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    leased_until TIMESTAMPTZ,
    delivered_at TIMESTAMPTZ,
    failed_at TIMESTAMPTZ,
    last_error TEXT,
    UNIQUE(activity_uri, inbox_uri)
);
CREATE INDEX federation_deliveries_ready_idx ON federation_deliveries(next_attempt_at, id) WHERE delivered_at IS NULL AND failed_at IS NULL;
ALTER TABLE federation_actors ADD COLUMN followers_uri TEXT;
CREATE TABLE federation_object_recipients (
    note_id TEXT NOT NULL REFERENCES notes(id),
    account_id TEXT NOT NULL REFERENCES accounts(id),
    inbox_uri TEXT NOT NULL,
    PRIMARY KEY(note_id, account_id)
);
CREATE TABLE federation_local_reactions (
    note_id TEXT NOT NULL REFERENCES notes(id),
    account_id TEXT NOT NULL REFERENCES accounts(id),
    activity_uri TEXT NOT NULL UNIQUE,
    emoji TEXT NOT NULL,
    PRIMARY KEY(note_id, account_id)
);
