CREATE TABLE link_cards (
    url text PRIMARY KEY CHECK (octet_length(url) <= 2048),
    title text CHECK (char_length(title) BETWEEN 1 AND 120),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 200),
    thumbnail bytea CHECK (octet_length(thumbnail) <= 8192),
    expires_at timestamptz NOT NULL
);
CREATE INDEX link_cards_expiry ON link_cards(expires_at);
