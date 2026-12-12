CREATE TABLE account_verified_emails (
    account_id text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    address text NOT NULL,
    address_key text NOT NULL UNIQUE,
    CHECK (octet_length(address) BETWEEN 1 AND 254),
    CHECK (address_key = lower(address COLLATE "C"))
);

CREATE TABLE email_identity_challenges (
    id text PRIMARY KEY,
    purpose smallint NOT NULL CHECK (purpose BETWEEN 1 AND 3),
    account_id text REFERENCES accounts(id) ON DELETE CASCADE,
    address text,
    captcha_revision text CHECK (captcha_revision IS NULL OR purpose = 1),
    scope_hash bytea NOT NULL CHECK (octet_length(scope_hash) = 32),
    proof_hash bytea NOT NULL CHECK (octet_length(proof_hash) = 32),
    expires_at timestamptz NOT NULL,
    tries smallint NOT NULL DEFAULT 0 CHECK (tries BETWEEN 0 AND 5),
    CHECK ((purpose <> 1) = (account_id IS NOT NULL)),
    CHECK ((purpose <> 3) = (address IS NOT NULL)),
    CHECK (octet_length(address) BETWEEN 1 AND 254)
);
CREATE INDEX email_identity_challenges_expiry ON email_identity_challenges (expires_at);
CREATE INDEX email_identity_challenges_account ON email_identity_challenges (account_id)
    WHERE account_id IS NOT NULL;

CREATE TABLE email_identity_budgets (
    key bytea PRIMARY KEY CHECK (octet_length(key) = 32),
    used integer NOT NULL CHECK (used > 0),
    expires_at timestamptz NOT NULL
);
CREATE INDEX email_identity_budgets_expiry ON email_identity_budgets (expires_at);
