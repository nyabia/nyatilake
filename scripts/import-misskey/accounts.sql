CREATE TEMP TABLE mk_user_map (old TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE) ON COMMIT DROP;
INSERT INTO mk_user_map
SELECT id, pg_temp.mk_id('user', id, pg_temp.mk_created(id)) FROM mk."user";
ANALYZE mk_user_map;

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk."user" u LEFT JOIN mk.user_keypair k ON k."userId" = u.id
               WHERE u.host IS NULL AND (k."userId" IS NULL OR k."publicKey" = '' OR k."privateKey" = '')) THEN
        RAISE EXCEPTION 'Missing source signing key for a local account';
    END IF;
    IF EXISTS (SELECT FROM mk."user" WHERE "requireSigninToViewContents"
               OR "makeNotesFollowersOnlyBefore" IS NOT NULL OR "makeNotesHiddenBefore" IS NOT NULL) THEN
        RAISE EXCEPTION 'Source contains account-specific visibility rules that require migration support';
    END IF;
    IF EXISTS (SELECT FROM mk."user" WHERE host IS NOT NULL AND (uri IS NULL OR inbox IS NULL)) THEN
        RAISE EXCEPTION 'Remote identity lacks an actor URI or inbox';
    END IF;
    IF EXISTS (SELECT FROM mk."user" u WHERE u.host IS NULL AND u."usernameLower" !~ '^[a-z0-9_]{1,32}$'
               AND NOT EXISTS (SELECT FROM mk.system_account s WHERE s."userId" = u.id)) THEN
        RAISE EXCEPTION 'Unexpected native account name shape';
    END IF;
END $$;

INSERT INTO accounts(id, username, host, display_name, bio, password_hash, created_at, is_suspended, is_bot, is_cat, profile_fields)
SELECT m.id, u."usernameLower", u.host, COALESCE(u.name, u.username), COALESCE(p.description, ''),
       '!', pg_temp.mk_created(u.id), u."isSuspended" OR u."isDeleted" OR u."movedToUri" IS NOT NULL, u."isBot", u."isCat",
       CASE WHEN u.host IS NULL THEN COALESCE((
           SELECT jsonb_agg(jsonb_build_object('name', field_name, 'value', field_value) ORDER BY ord)
           FROM (
               SELECT ord, field_name, field_value
               FROM jsonb_array_elements(CASE WHEN jsonb_typeof(p.fields) = 'array' THEN p.fields ELSE '[]' END)
                   WITH ORDINALITY AS source(entry, ord)
               CROSS JOIN LATERAL (
                   SELECT regexp_replace(entry->>'name', '^[[:space:]]+|[[:space:]]+$', '', 'g') AS field_name,
                          regexp_replace(entry->>'value', '^[[:space:]]+|[[:space:]]+$', '', 'g') AS field_value
               ) clean
               WHERE jsonb_typeof(entry->'name') = 'string' AND jsonb_typeof(entry->'value') = 'string'
                 AND char_length(field_name) BETWEEN 1 AND 255 AND char_length(field_value) BETWEEN 1 AND 255
                 AND field_name !~ '[[:cntrl:]]' AND field_value !~ '[[:cntrl:]]'
               ORDER BY ord
               LIMIT 4
           ) valid_fields
       ), '[]') ELSE '[]' END
FROM mk."user" u
JOIN mk_user_map m ON m.old = u.id
LEFT JOIN mk.user_profile p ON p."userId" = u.id;

INSERT INTO account_follow_policies(account_id, approval_required, public_followers)
SELECT m.id, u."isLocked", COALESCE(p."followersVisibility"::text = 'public', false)
FROM mk."user" u
JOIN mk_user_map m ON m.old = u.id
LEFT JOIN mk.user_profile p ON p."userId" = u.id
WHERE u.host IS NULL AND (u."isLocked" OR p."followersVisibility"::text IS DISTINCT FROM 'public');

UPDATE site_settings SET guest_content = (SELECT "ugcVisibilityForVisitor" FROM mk.meta);

INSERT INTO federation_local_keys(account_id, public_key, private_key, created_at, misskey_id, misskey_key_suffix)
SELECT m.id, k."publicKey", k."privateKey", pg_temp.mk_created(u.id), u.id, '#main-key'
FROM mk."user" u
JOIN mk_user_map m ON m.old = u.id
JOIN mk.user_keypair k ON k."userId" = u.id
WHERE u.host IS NULL;

INSERT INTO federation_actors(account_id, actor_uri, inbox_uri, shared_inbox_uri, public_key_id, public_key,
                              fetched_at, followers_uri, raw_json)
SELECT m.id, u.uri, u.inbox, u."sharedInbox", pk."keyId", pk."keyPem",
       COALESCE(u."lastFetchedAt", pg_temp.mk_created(u.id)), u."followersUri", jsonb_build_object('manuallyApprovesFollowers',u."isLocked")
FROM mk."user" u
JOIN mk_user_map m ON m.old = u.id
LEFT JOIN mk.user_publickey pk ON pk."userId" = u.id
WHERE u.host IS NOT NULL;

DO $$
BEGIN
    IF (SELECT count(*) FROM accounts) <> (SELECT count(*) FROM mk_user_map)
       OR (SELECT count(*) FROM federation_actors) <> (SELECT count(*) FROM mk."user" WHERE host IS NOT NULL)
       OR EXISTS (SELECT FROM mk.user_keypair k JOIN mk."user" u ON u.id=k."userId" AND u.host IS NULL
                  JOIN mk_user_map a ON a.old=u.id
                  LEFT JOIN federation_local_keys f ON f.account_id=a.id
                  WHERE (f.misskey_id, f.public_key, f.private_key) IS DISTINCT FROM (u.id::text, k."publicKey"::text, k."privateKey"::text)) THEN
        RAISE EXCEPTION 'Misskey account identity or signing key reconciliation failed';
    END IF;
END $$;
