CREATE TABLE account_decks (
    account_id text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    revision bigint NOT NULL CHECK (revision > 0),
    layout jsonb NOT NULL CHECK (jsonb_typeof(layout) = 'object')
);
