CREATE TEMP TABLE edits ON COMMIT DROP AS SELECT * FROM jsonb_to_recordset(
    coalesce((SELECT jsonb_agg(convert_from(decode(hex,'hex'),'UTF8')::jsonb) FROM patch),'[]'::jsonb)
) AS p(source_id text, old_name text, old_bio text, new_name text, new_bio text);
ALTER TABLE edits ADD PRIMARY KEY(source_id);
DO $$ BEGIN
    IF EXISTS (SELECT FROM edits e LEFT JOIN public."user" u ON u.id=e.source_id LEFT JOIN public.user_profile p ON p."userId"=u.id
        WHERE u.id IS NULL OR u.host IS NOT NULL OR p."userId" IS NULL OR coalesce(u.name,u.username) IS DISTINCT FROM e.old_name
          OR coalesce(p.description,'') IS DISTINCT FROM e.old_bio OR e.new_name IS NULL OR e.new_bio IS NULL
          OR char_length(e.new_name) NOT BETWEEN 1 AND 50 OR char_length(e.new_bio)>500) THEN RAISE EXCEPTION 'Profile identity or original value differs'; END IF;
END $$;
UPDATE public."user" u SET name=CASE WHEN e.new_name <> e.old_name THEN e.new_name ELSE u.name END, "updatedAt"=CURRENT_TIMESTAMP
FROM edits e WHERE u.id=e.source_id;
UPDATE public.user_profile p SET description=e.new_bio FROM edits e WHERE p."userId"=e.source_id AND e.old_bio<>e.new_bio;
DO $$ BEGIN
    IF EXISTS (SELECT FROM edits e JOIN public."user" u ON u.id=e.source_id JOIN public.user_profile p ON p."userId"=u.id
        WHERE coalesce(u.name,u.username) IS DISTINCT FROM e.new_name OR coalesce(p.description,'') IS DISTINCT FROM e.new_bio) THEN RAISE EXCEPTION 'Profile verification failed'; END IF;
END $$;
COMMIT;
