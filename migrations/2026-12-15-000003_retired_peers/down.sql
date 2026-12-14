CREATE OR REPLACE FUNCTION federation_contact_allowed(candidate text, delivery boolean) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT candidate IS NOT NULL AND EXISTS (SELECT FROM site_settings WHERE id
        AND (federation_mode = 'all' OR federation_mode = 'specified' AND federation_has_rule(candidate, 'allowed')))
        AND NOT federation_has_rule(candidate, 'blocked')
        AND (NOT delivery OR NOT EXISTS (SELECT FROM federation_suspensions WHERE host = lower(rtrim(candidate,'.'))))
$$;

DROP FUNCTION retirement_peer_host(text);
DROP TABLE federation_retired_peers;
