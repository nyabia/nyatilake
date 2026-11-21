CREATE TABLE federation_site_profiles (
    host text PRIMARY KEY,
    name text CHECK (char_length(name) BETWEEN 1 AND 100),
    icon bytea CHECK (octet_length(icon) <= 32768),
    pending boolean NOT NULL DEFAULT true,
    next_attempt timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX federation_site_profiles_pending ON federation_site_profiles (next_attempt) WHERE pending;
