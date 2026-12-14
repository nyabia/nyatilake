CREATE TABLE federation_retired_peers (
    authority text PRIMARY KEY CHECK (length(authority) BETWEEN 1 AND 260
        AND authority ~ '^([a-z0-9._-]+|\[[0-9a-f:]+\])(:[0-9]{1,5})?$')
);

CREATE FUNCTION retirement_peer_host(host text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE WHEN strpos(host, ':') = 0 THEN lower(rtrim(host, '.'))
        ELSE lower(regexp_replace(regexp_replace(host, ':443$', ''), '\.+(:[0-9]+)?$', '\1')) END
$$;

CREATE OR REPLACE FUNCTION federation_contact_allowed(candidate text, delivery boolean) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT candidate IS NOT NULL AND EXISTS (SELECT FROM site_settings WHERE id
        AND (federation_mode = 'all' OR federation_mode = 'specified' AND federation_has_rule(candidate, 'allowed')))
        AND NOT federation_has_rule(candidate, 'blocked')
        AND NOT EXISTS (SELECT FROM federation_retired_peers WHERE authority = retirement_peer_host(candidate))
        AND (NOT delivery OR NOT EXISTS (SELECT FROM federation_suspensions WHERE host = lower(rtrim(candidate,'.'))))
$$;
