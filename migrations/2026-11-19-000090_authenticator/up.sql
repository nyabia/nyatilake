CREATE TABLE account_authenticators (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    secret TEXT NOT NULL CHECK (secret <> ''),
    last_step BIGINT
);
