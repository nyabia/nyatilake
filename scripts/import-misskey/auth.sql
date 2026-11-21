DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM mk.user_profile p JOIN mk."user" u ON u.id=p."userId"
        WHERE u.host IS NULL AND (
            p."usePasswordLessLogin" OR p."securityKeysAvailable"
            OR (p."twoFactorEnabled" AND (p."twoFactorSecret" IS NULL
                OR upper(p."twoFactorSecret") !~ '^[A-Z2-7]{32}$'
                OR cardinality(p."twoFactorBackupSecret") > 0))
            OR (p.password IS NOT NULL AND p.password !~ '^\$(2[aby]\$|argon2(id|i|d)\$)')
        )
    ) THEN
        RAISE EXCEPTION 'The source contains an unsupported local authentication method';
    END IF;
END
$$;

INSERT INTO public.account_authenticators(account_id,secret)
SELECT um.id,upper(p."twoFactorSecret")
FROM mk.user_profile p JOIN mk_user_map um ON um.old=p."userId"
JOIN public.accounts a ON a.id=um.id
WHERE a.host IS NULL AND p."twoFactorEnabled";

UPDATE public.accounts a SET password_hash=p.password
FROM mk.user_profile p JOIN mk_user_map um ON um.old=p."userId"
WHERE a.id=um.id AND a.host IS NULL AND p.password IS NOT NULL;
