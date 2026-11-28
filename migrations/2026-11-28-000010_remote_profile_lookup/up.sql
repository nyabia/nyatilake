CREATE INDEX accounts_remote_profile_lookup ON accounts (host, lower(username)) WHERE host IS NOT NULL;
