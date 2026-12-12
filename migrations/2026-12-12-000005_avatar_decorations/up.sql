CREATE TABLE avatar_decoration_refresh (
    account_id TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    next_at TIMESTAMPTZ NOT NULL,
    claim TEXT NOT NULL,
    version TEXT,
    asset_origins TEXT[] NOT NULL DEFAULT '{}',
    actor_username TEXT
);
