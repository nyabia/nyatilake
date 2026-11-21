CREATE TEMP TABLE mk_reactions ON COMMIT DROP AS
SELECT u.id AS account, n.id AS note, r.id AS source_id, pg_temp.mk_created(r.id) AS created,
       CASE WHEN r.reaction ~ '^:[A-Za-z0-9_]+@[.]:$' THEN replace(r.reaction, '@.:', ':')
            ELSE r.reaction END AS emoji,
       a.host IS NULL AS local_actor, author.host IS NULL AS local_note
FROM mk.note_reaction r
JOIN mk_user_map u ON u.old = r."userId"
JOIN mk_note_map n ON n.old = r."noteId"
JOIN accounts a ON a.id = u.id
JOIN notes imported ON imported.id = n.id
JOIN accounts author ON author.id = imported.author_id;

INSERT INTO reactions (note_id, account_id, emoji, created_at)
SELECT note, account, emoji, created FROM mk_reactions ON CONFLICT (note_id, account_id) DO NOTHING;

INSERT INTO federation_local_reactions (note_id, account_id, activity_uri, emoji)
SELECT note, account, current_setting('nyatilake.import_origin') || '/likes/' || source_id, emoji
FROM mk_reactions WHERE local_actor AND NOT local_note ON CONFLICT (note_id, account_id) DO NOTHING;

INSERT INTO federation_reactions (note_id, actor_id, activity_uri)
SELECT note, account, NULL FROM mk_reactions WHERE NOT local_actor ON CONFLICT (note_id, actor_id) DO NOTHING;
