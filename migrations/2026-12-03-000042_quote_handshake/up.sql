-- Only an explicit request can authorize a reference-only instrument before Create.
CREATE TABLE federation_quote_grants (
    quote_id text PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    target_id text NOT NULL REFERENCES notes(id) ON DELETE CASCADE
);

-- Outstanding requests survive delivery cleanup. Refusal/withdrawal is terminal.
CREATE TABLE federation_quote_requests (
    quote_id text PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    target_id text NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    issuer_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'accepted', 'denied')),
    approval_uri text UNIQUE,
    CHECK (state <> 'accepted' OR approval_uri IS NOT NULL),
    CHECK (state <> 'pending' OR approval_uri IS NULL)
);
