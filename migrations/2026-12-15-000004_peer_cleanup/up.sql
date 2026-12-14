-- Keep the minimum attribution needed for retirement, not private media URLs.
-- A site icon fetched from a CDN can be shared by several instances.
CREATE TABLE remote_cache_peers (
    cache_id text NOT NULL REFERENCES remote_cache(id) ON DELETE CASCADE,
    authority text NOT NULL,
    PRIMARY KEY (authority, cache_id)
);
CREATE INDEX remote_cache_peers_id ON remote_cache_peers(cache_id);
CREATE INDEX accounts_retirement_peer ON accounts(retirement_peer_host(host)) WHERE host IS NOT NULL;

-- An absent scope owner is different from a local owner (one row with NULL).
CREATE FUNCTION remote_cache_scope_peer(scope text, site_peer text)
RETURNS TABLE(authority text) LANGUAGE plpgsql STABLE AS $$
DECLARE kind text := split_part(scope, '/', 1); suffix text := substr(scope, length(kind) + 2);
BEGIN
    IF kind IN ('profile', 'name', 'avatar-decoration') THEN
        RETURN QUERY SELECT retirement_peer_host(a.host) FROM accounts a WHERE a.id = suffix;
    ELSIF kind = 'attachments' THEN
        RETURN QUERY SELECT retirement_peer_host(a.host) FROM remote_attachments m
            JOIN notes n ON n.id = m.note_id JOIN accounts a ON a.id = n.author_id WHERE m.id = suffix;
    ELSIF kind = 'note' THEN
        RETURN QUERY SELECT retirement_peer_host(a.host) FROM notes n JOIN accounts a ON a.id = n.author_id
            WHERE n.id = suffix;
    ELSIF kind = 'reaction' THEN
        RETURN QUERY SELECT retirement_peer_host(trim(trailing ':' from split_part(e.reaction_key, '@', 2)))
            FROM remote_reaction_emojis e WHERE e.icon_id = suffix;
    ELSIF kind = 'known-remote' THEN
        RETURN QUERY SELECT retirement_peer_host(k.host) FROM known_remote_emojis k WHERE k.page_key = suffix;
    ELSIF kind = 'site-icons' THEN
        RETURN QUERY SELECT retirement_peer_host(coalesce(site_peer, nullif(suffix, '')));
    ELSE
        RETURN QUERY SELECT NULL::text;
    END IF;
END $$;

-- Same length-delimited SHA-256 as remote_cache::public_id. Pre-upgrade rows
-- with a lost/changed source cannot be attributed; normal expiry handles them.
CREATE FUNCTION retirement_cache_id(scope text, source text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT encode(sha256(decode('7075626c696300', 'hex') || int8send(octet_length(s)::bigint) || s
        || int8send(octet_length(u)::bigint) || u), 'hex')
    FROM (SELECT convert_to(scope, 'UTF8') AS s, convert_to(source, 'UTF8') AS u) bytes
$$;

CREATE INDEX site_profiles_shared_icon ON federation_site_profiles(retirement_cache_id('site-icons', icon_source)) WHERE icon_source IS NOT NULL;
