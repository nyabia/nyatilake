DO $$
BEGIN
    IF (SELECT count(*) FROM mk.meta) <> 1 THEN
        RAISE EXCEPTION 'Expected exactly one source instance configuration';
    END IF;
    IF EXISTS (SELECT FROM mk.role WHERE "isAdministrator" OR "isModerator") THEN
        RAISE EXCEPTION 'Review privileged role semantics before assigning administration';
    END IF;
    IF NOT EXISTS (SELECT FROM mk.meta m JOIN mk."user" u ON u.id=m."rootUserId"
                   WHERE u.host IS NULL AND NOT u."isSuspended" AND NOT u."isDeleted") THEN
        RAISE EXCEPTION 'The source has no active local instance owner';
    END IF;
END
$$;

UPDATE public.accounts a SET is_admin=true
FROM mk.meta m JOIN mk_user_map u ON u.old=m."rootUserId" WHERE a.id=u.id;
UPDATE public.site_settings s
SET name=coalesce(m.name,''), description=coalesce(m.description,''),
    rules=coalesce(array_to_string(m."serverRules", E'\n'),''),
    terms=coalesce(m."termsOfServiceUrl",''), privacy=coalesce(m."privacyPolicyUrl",'')
FROM mk.meta m WHERE s.id;
