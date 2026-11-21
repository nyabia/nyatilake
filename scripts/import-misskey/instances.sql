UPDATE site_settings s SET federation_mode=m.federation::text FROM mk.meta m WHERE s.id;
INSERT INTO federation_site_profiles (host, name, pending)
SELECT DISTINCT ON (lower(rtrim(host, '.'))) lower(rtrim(host, '.')), left(trim(to_jsonb(i)->>'name'), 100), false
FROM mk.instance i WHERE nullif(trim(to_jsonb(i)->>'name'), '') IS NOT NULL
ORDER BY lower(rtrim(host, '.')), trim(to_jsonb(i)->>'name')
ON CONFLICT (host) DO UPDATE SET name = EXCLUDED.name WHERE federation_site_profiles.name IS NULL;

CREATE TEMP TABLE mk_domain_rules ON COMMIT DROP AS
SELECT 'blocked'::text AS rule, lower(rtrim(host,'.')) AS host FROM mk.meta, unnest("blockedHosts") host
UNION
SELECT 'silenced', lower(rtrim(host,'.')) FROM mk.meta, unnest("silencedHosts") host
UNION
SELECT 'allowed', lower(rtrim(host,'.')) FROM mk.meta, unnest("federationHosts") host;

INSERT INTO federation_domain_rules(rule, host) SELECT rule, host FROM mk_domain_rules ON CONFLICT DO NOTHING;
INSERT INTO federation_suspensions(host, reason)
SELECT lower(rtrim(host,'.')), "suspensionState"::text FROM mk.instance WHERE "suspensionState" <> 'none'
ON CONFLICT (host) DO NOTHING;

DO $$
BEGIN
    IF EXISTS (SELECT rule, host FROM mk_domain_rules EXCEPT SELECT rule, host FROM federation_domain_rules)
       OR EXISTS (SELECT lower(rtrim(host,'.')), "suspensionState"::text FROM mk.instance WHERE "suspensionState" <> 'none'
                  EXCEPT SELECT host, reason FROM federation_suspensions)
       OR NOT EXISTS (SELECT FROM mk.meta m JOIN site_settings s ON s.id AND s.federation_mode=m.federation::text) THEN
        RAISE EXCEPTION 'Misskey instance moderation rules differ';
    END IF;
END $$;
SELECT rule, count(*) AS verified FROM mk_domain_rules JOIN federation_domain_rules USING (rule, host) GROUP BY rule ORDER BY rule;
SELECT reason, count(*) AS verified FROM federation_suspensions f JOIN mk.instance i ON lower(rtrim(i.host,'.'))=f.host AND i."suspensionState"::text=f.reason GROUP BY reason ORDER BY reason;
