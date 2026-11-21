CREATE TEMP TABLE mk_deferred (old TEXT PRIMARY KEY, reason TEXT NOT NULL) ON COMMIT DROP;

CREATE TEMP TABLE mk_private_reply ON COMMIT DROP AS
SELECT n.id AS old, parent."userId" AS parent_author, parent."visibleUserIds" AS parent_recipients,
       n.visibility::text IN ('public','home') AND (n."userId"=parent."userId" OR n."userId"=ANY(parent."visibleUserIds")) AS known
FROM mk_import_notes n JOIN mk.note parent ON parent.id=n."replyId"
WHERE n.visibility<>'specified' AND parent.visibility='specified' AND NOT n."localOnly";
CREATE UNIQUE INDEX ON mk_private_reply(old);

INSERT INTO mk_deferred(old, reason)
SELECT id, reason FROM (
    SELECT n.id, CASE WHEN n."localOnly" THEN 'local-only'
                    WHEN n.visibility::text NOT IN ('public','home','followers','specified') THEN 'unknown-audience'
                    WHEN NOT r.known THEN 'unknown-private-reply-audience'
                    WHEN n."channelId" IS NOT NULL THEN 'channel'
                    WHEN n."hasPoll" AND (p."noteId" IS NULL OR p."userId"<>n."userId"
                         OR p."noteVisibility"::text<>n.visibility::text OR p."channelId" IS DISTINCT FROM n."channelId"
                         OR cardinality(p.choices)=0 OR cardinality(p.votes)<>cardinality(p.choices)
                         OR array_position(p.choices,NULL) IS NOT NULL OR array_position(p.votes,NULL) IS NOT NULL OR 0>ANY(p.votes))
                    THEN 'unknown-poll'
                    WHEN original."localOnly" THEN 'renote-target-deferred'
               END AS reason
    FROM mk_import_notes n LEFT JOIN mk_private_reply r ON r.old=n.id
    LEFT JOIN mk.poll p ON p."noteId"=n.id
    LEFT JOIN mk.note original ON original.id=n."renoteId"
) candidate WHERE reason IS NOT NULL;

WITH RECURSIVE hidden(old) AS (
    SELECT old FROM mk_deferred
    UNION
    SELECT n.id FROM mk_import_notes n JOIN hidden h ON n."renoteId" = h.old
)
INSERT INTO mk_deferred(old, reason)
SELECT old, 'renote-target-deferred' FROM hidden ON CONFLICT DO NOTHING;
ANALYZE mk_deferred;

INSERT INTO misskey_deferred_notes(source_id, reason, source_note)
SELECT n.id, d.reason, to_jsonb(n) || jsonb_strip_nulls(jsonb_build_object(
    'poll', (SELECT to_jsonb(p) FROM mk.poll p WHERE p."noteId" = n.id),
    'ballots', (SELECT jsonb_agg(to_jsonb(v) ORDER BY v.id) FROM mk.poll_vote v WHERE v."noteId" = n.id)
))
FROM mk_deferred d JOIN mk.note n ON n.id = d.old
WHERE d.reason <> 'local-only'
ON CONFLICT (source_id) DO UPDATE SET reason=EXCLUDED.reason, source_note=EXCLUDED.source_note;

CREATE TEMP TABLE mk_note_map (
    old TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, created TIMESTAMPTZ NOT NULL
) ON COMMIT DROP;

INSERT INTO mk_note_map(old, id, created)
SELECT id, pg_temp.mk_id('note', id, created), created FROM (
    SELECT n.id, pg_temp.mk_created(n.id) AS created FROM mk_import_notes n
    WHERE NOT EXISTS (SELECT FROM mk_deferred d WHERE d.old = n.id)
    OFFSET 0
) source;
ANALYZE mk_note_map;

INSERT INTO notes(id, author_id, audience_id, text, cw, visibility, reply_to, renote_of, pure_renote,
                  request_id, created_at, is_mfm, misskey_id, local_author)
SELECT m.id, author.id, author.id, COALESCE(n.text, ''), n.cw, CASE WHEN r.known THEN 'specified' ELSE n.visibility::text END,
       COALESCE(parent.id,known_parent.id), COALESCE(original.id,known_original.id),
       COALESCE(original.id,known_original.id) IS NOT NULL AND n.text IS NULL AND n.cw IS NULL AND n."replyId" IS NULL AND NOT n."hasPoll" AND cardinality(n."fileIds") = 0,
       'misskey:' || n.id, m.created, u.host IS NULL, n.id, u.host IS NULL
FROM mk_note_map m
JOIN mk.note n ON n.id = m.old
JOIN mk_user_map author ON author.old = n."userId"
JOIN mk."user" u ON u.id = author.old
LEFT JOIN mk_note_map parent ON parent.old = n."replyId"
LEFT JOIN mk_note_map original ON original.old = n."renoteId"
LEFT JOIN notes known_parent ON known_parent.misskey_id = n."replyId"
LEFT JOIN notes known_original ON known_original.misskey_id = n."renoteId"
LEFT JOIN mk_private_reply r ON r.old=n.id;

INSERT INTO note_history(note_id,title,source_visibility)
SELECT m.id,n.name,CASE WHEN r.known THEN n.visibility::text END
FROM mk_note_map m JOIN mk.note n ON n.id=m.old LEFT JOIN mk_private_reply r ON r.old=m.old
WHERE n.name IS NOT NULL OR r.known;

INSERT INTO note_polls(note_id,choices,votes,multiple,expires_at)
SELECT m.id,p.choices,p.votes,p.multiple,p."expiresAt"
FROM mk.poll p JOIN mk.note n ON n.id=p."noteId" AND n."hasPoll" JOIN mk_note_map m ON m.old=n.id;

INSERT INTO note_poll_votes(source_id,note_id,account_id,choice)
SELECT v.id,m.id,a.id,v.choice FROM mk.poll_vote v JOIN mk_user_map a ON a.old=v."userId"
JOIN mk_note_map m ON m.old=v."noteId" JOIN note_polls p ON p.note_id=m.id;

INSERT INTO misskey_note_recipients(note_id,account_id)
SELECT DISTINCT m.id,a.id FROM mk_private_reply r JOIN mk_note_map m ON m.old=r.old
CROSS JOIN LATERAL unnest(r.parent_recipients || ARRAY[r.parent_author]) recipient(old)
JOIN mk_user_map a ON a.old=recipient.old
WHERE r.known;

INSERT INTO misskey_reply_references(note_id, source_parent_id)
SELECT m.id, n."replyId" FROM mk.note n JOIN mk_note_map m ON m.old = n.id
JOIN mk_deferred p ON p.old = n."replyId" AND p.reason <> 'local-only';

UPDATE notes child SET reply_to=parent.id
FROM misskey_reply_references r JOIN mk_note_map parent ON parent.old=r.source_parent_id
WHERE child.id=r.note_id AND child.reply_to IS NULL;
DELETE FROM misskey_reply_references r USING mk_note_map parent WHERE parent.old=r.source_parent_id;
DELETE FROM misskey_deferred_notes d USING mk_note_map m WHERE d.source_id=m.old;

INSERT INTO note_mentions(note_id, account_id)
SELECT DISTINCT m.id, a.id
FROM mk.note n JOIN mk_note_map m ON m.old = n.id
CROSS JOIN LATERAL unnest(n.mentions) AS mention(old)
JOIN mk_user_map a ON a.old = mention.old;

INSERT INTO misskey_note_recipients(note_id, account_id)
SELECT m.id, a.id FROM mk.note n JOIN mk_note_map m ON m.old = n.id
CROSS JOIN LATERAL unnest(n.mentions || array_remove(ARRAY[n."replyUserId"],NULL)) AS recipient(old)
JOIN mk_user_map a ON a.old = recipient.old
WHERE n.visibility = 'followers'
ON CONFLICT DO NOTHING;

INSERT INTO misskey_note_recipients(note_id, account_id)
SELECT m.id, a.id FROM mk.note n JOIN mk_note_map m ON m.old=n.id
CROSS JOIN LATERAL unnest(n."visibleUserIds") recipient(old)
JOIN mk_user_map a ON a.old=recipient.old
WHERE n.visibility='specified'
ON CONFLICT DO NOTHING;

INSERT INTO misskey_unmapped_recipients(note_id, source_user_id)
SELECT DISTINCT m.id, recipient.old FROM mk.note n JOIN mk_note_map m ON m.old=n.id
CROSS JOIN LATERAL unnest(n."visibleUserIds") recipient(old)
WHERE n.visibility='specified' AND NOT EXISTS (SELECT FROM mk_user_map a WHERE a.old=recipient.old);

INSERT INTO federation_objects(object_uri, note_id, actor_id, raw_json)
SELECT n.uri, m.id, a.id, '{}'
FROM mk.note n JOIN mk_note_map m ON m.old = n.id
JOIN mk_user_map a ON a.old = n."userId"
JOIN mk."user" u ON u.id = a.old
WHERE u.host IS NOT NULL;

SELECT reason, count(*) FROM mk_deferred GROUP BY reason ORDER BY reason;

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_note_map m JOIN mk.note s ON s.id=m.old
               LEFT JOIN notes n ON n.id=m.id LEFT JOIN mk_private_reply r ON r.old=m.old
               WHERE s."localOnly" OR n.misskey_id IS DISTINCT FROM m.old
                   OR n.visibility IS DISTINCT FROM CASE WHEN r.known THEN 'specified' ELSE s.visibility::text END
                   OR n.text IS DISTINCT FROM COALESCE(s.text,''))
       OR EXISTS (SELECT FROM mk.note s JOIN mk_note_map m ON m.old = s.id
                  LEFT JOIN federation_objects o ON o.note_id = m.id
                  WHERE s.uri IS DISTINCT FROM o.object_uri)
    THEN
        RAISE EXCEPTION 'Misskey note coverage, visibility, text or canonical URI differs';
    END IF;
END $$;

\ir bookmarks.sql
\ir verify-history.sql
