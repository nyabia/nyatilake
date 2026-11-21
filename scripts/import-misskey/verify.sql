DO $$
BEGIN
    IF (SELECT count(*) FROM mk."user") <> (SELECT count(*) FROM public.accounts)
        OR EXISTS (SELECT FROM mk."user" u JOIN mk_user_map m ON m.old=u.id
            LEFT JOIN public.accounts a ON a.id=m.id
            WHERE a.id IS NULL OR a.host IS DISTINCT FROM u.host
                  OR a.username IS DISTINCT FROM u."usernameLower") THEN
        RAISE EXCEPTION 'Imported identities do not match the source';
    END IF;
    IF EXISTS (SELECT FROM mk."user" u JOIN mk_user_map m ON m.old=u.id
            LEFT JOIN mk.user_keypair sk ON sk."userId"=u.id
            LEFT JOIN public.federation_local_keys k ON k.account_id=m.id
            WHERE u.host IS NULL AND (k.misskey_id IS DISTINCT FROM u.id
                OR k.public_key IS DISTINCT FROM sk."publicKey" OR k.private_key IS DISTINCT FROM sk."privateKey"))
        OR EXISTS (SELECT FROM mk.user_profile p JOIN mk_user_map m ON m.old=p."userId"
            JOIN public.accounts a ON a.id=m.id
            LEFT JOIN public.account_authenticators f ON f.account_id=m.id
            WHERE a.host IS NULL AND ((p.password IS NOT NULL AND a.password_hash IS DISTINCT FROM p.password)
                OR p."twoFactorEnabled" IS DISTINCT FROM (f.account_id IS NOT NULL)
                OR (p."twoFactorEnabled" AND f.secret IS DISTINCT FROM upper(p."twoFactorSecret")))) THEN
        RAISE EXCEPTION 'Imported keys or authentication policy do not match the source';
    END IF;
    IF (SELECT count(*) FROM mk.note WHERE NOT "localOnly")
        <> (SELECT count(*) FROM public.notes) + (SELECT count(*) FROM public.misskey_deferred_notes)
        OR EXISTS (SELECT FROM mk.note n LEFT JOIN public.notes d ON d.misskey_id=n.id
            LEFT JOIN public.misskey_deferred_notes f ON f.source_id=n.id
            WHERE (CASE WHEN d.id IS NOT NULL THEN 1 ELSE 0 END + CASE WHEN f.source_id IS NOT NULL THEN 1 ELSE 0 END)
                <> CASE WHEN n."localOnly" THEN 0 ELSE 1 END) THEN
        RAISE EXCEPTION 'Imported, deferred, and excluded notes do not partition the source';
    END IF;
    IF EXISTS (SELECT FROM public.notes d JOIN mk.note n ON n.id=d.misskey_id
            JOIN mk_user_map a ON a.old=n."userId"
            JOIN mk."user" u ON u.id=a.old
            WHERE d.author_id IS DISTINCT FROM a.id OR d.visibility IS DISTINCT FROM CASE WHEN EXISTS (SELECT FROM mk_private_reply r WHERE r.old=n.id AND r.known) THEN 'specified' ELSE n.visibility::text END
                OR d.text IS DISTINCT FROM coalesce(n.text,'') OR d.cw IS DISTINCT FROM n.cw
                OR d.is_mfm IS DISTINCT FROM (u.host IS NULL)) THEN
        RAISE EXCEPTION 'Imported authorship, content, format or visibility differs from the source';
    END IF;
END
$$;
SELECT (SELECT count(*) FROM public.accounts) AS accounts,
       (SELECT count(*) FROM public.notes) AS readable_model_notes,
       (SELECT count(*) FROM public.misskey_deferred_notes) AS deferred_notes,
       (SELECT count(*) FROM mk.note WHERE "localOnly") AS excluded_local_only,
       (SELECT count(*) FROM public.federation_local_keys WHERE misskey_id IS NOT NULL) AS signing_keys;
