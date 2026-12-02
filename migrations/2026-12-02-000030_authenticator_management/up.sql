CREATE TABLE account_authenticator_setups (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    session_hash TEXT NOT NULL REFERENCES sessions(token_hash) ON DELETE CASCADE,
    secret TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX account_authenticator_setups_session_idx ON account_authenticator_setups(session_hash);

CREATE TABLE account_authenticator_attempts (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    attempt_count INTEGER NOT NULL CHECK (attempt_count > 0),
    resets_at TIMESTAMPTZ NOT NULL
);
