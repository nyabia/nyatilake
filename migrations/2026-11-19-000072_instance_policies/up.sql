ALTER TABLE site_settings ADD COLUMN federation_mode text NOT NULL DEFAULT 'all'
    CHECK (federation_mode IN ('all','specified','none'));
CREATE TABLE federation_domain_rules (
    rule text NOT NULL CHECK (rule IN ('blocked', 'silenced', 'allowed')),
    host text NOT NULL CHECK (host <> '' AND host = lower(host)),
    PRIMARY KEY (rule, host)
);
CREATE TABLE federation_suspensions (
    host text PRIMARY KEY,
    reason text NOT NULL CHECK (reason IN ('manuallySuspended', 'goneSuspended', 'autoSuspendedForNotResponding'))
);
CREATE FUNCTION federation_has_rule(candidate text, policy text) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT EXISTS (SELECT FROM federation_domain_rules d WHERE d.rule = policy
        AND right('.' || lower(rtrim(candidate,'.')), length(d.host) + 1) = '.' || d.host)
$$;
CREATE FUNCTION federation_contact_allowed(candidate text, delivery boolean) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT candidate IS NOT NULL AND EXISTS (SELECT FROM site_settings WHERE id
        AND (federation_mode = 'all' OR federation_mode = 'specified' AND federation_has_rule(candidate, 'allowed')))
        AND NOT federation_has_rule(candidate, 'blocked')
        AND (NOT delivery OR NOT EXISTS (SELECT FROM federation_suspensions WHERE host = lower(rtrim(candidate,'.'))))
$$;
