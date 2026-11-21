CREATE TEMP TABLE mk_follows ON COMMIT DROP AS
SELECT a.id AS follower, b.id AS followee, pg_temp.mk_created(f.id) AS created, f."withReplies" AS with_replies,
       a_user.host IS NULL AS local_follower, b_user.host IS NULL AS local_followee,
       CASE WHEN a_user.host IS NULL AND b_user.host IS NOT NULL THEN
           current_setting('nyatilake.import_origin') || '/follows/' || f."followerId" || '/' || f."followeeId"
       END AS follow_uri
FROM mk.following f
JOIN mk_user_map a ON a.old = f."followerId"
JOIN mk_user_map b ON b.old = f."followeeId"
JOIN accounts a_user ON a_user.id = a.id
JOIN accounts b_user ON b_user.id = b.id;

CREATE TEMP TABLE mk_follow_requests ON COMMIT DROP AS
SELECT a.id AS follower, b.id AS followee, r."withReplies" AS with_replies,
       CASE WHEN r."requestId" IS NOT NULL THEN r."requestId"
            WHEN a_user.host IS NULL THEN current_setting('nyatilake.import_origin') || '/follows/' || r.id
       END AS follow_uri
FROM mk.follow_request r
JOIN mk_user_map a ON a.old = r."followerId"
JOIN mk_user_map b ON b.old = r."followeeId"
JOIN accounts a_user ON a_user.id = a.id;

CREATE TEMP TABLE mk_blocks ON COMMIT DROP AS
SELECT a.id AS blocker, b.id AS blocked, pg_temp.mk_created(e.id) AS created
FROM mk.blocking e
JOIN mk_user_map a ON a.old = e."blockerId"
JOIN mk_user_map b ON b.old = e."blockeeId";

CREATE TEMP TABLE mk_renote_mutes ON COMMIT DROP AS
SELECT a.id AS muter, b.id AS muted, pg_temp.mk_created(e.id) AS created
FROM mk.renote_muting e
JOIN mk_user_map a ON a.old = e."muterId"
JOIN mk_user_map b ON b.old = e."muteeId";

CREATE TEMP TABLE mk_mutes ON COMMIT DROP AS
SELECT a.id AS muter, b.id AS muted, pg_temp.mk_created(e.id) AS created, e."expiresAt" AS expires
FROM mk.muting e
JOIN mk_user_map a ON a.old = e."muterId"
JOIN mk_user_map b ON b.old = e."muteeId"
WHERE e."expiresAt" IS NULL OR e."expiresAt" > now();

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_mutes WHERE expires IS NOT NULL) THEN
        RAISE EXCEPTION 'An active timed mute requires expiry support in NyatiLake';
    END IF;
    IF EXISTS (SELECT FROM mk_follow_requests r JOIN accounts a ON a.id=r.follower JOIN accounts b ON b.id=r.followee WHERE a.host IS NOT NULL OR b.host IS NULL) THEN
        RAISE EXCEPTION 'Pending incoming or local follow requests require approval support in NyatiLake';
    END IF;
END $$;

INSERT INTO follows (follower_id, followee_id, created_at, with_replies)
SELECT follower, followee, created, with_replies FROM mk_follows
ON CONFLICT (follower_id, followee_id) DO NOTHING;

CREATE TEMP TABLE mk_federated_follows ON COMMIT DROP AS
SELECT follower, followee, follow_uri, 'accepted'::text AS state, with_replies FROM mk_follows
WHERE local_follower <> local_followee
UNION ALL
SELECT follower, followee, follow_uri, 'pending', with_replies FROM mk_follow_requests;

INSERT INTO federation_follows (follower_id, followee_id, follow_uri, state, with_replies, request_id)
SELECT follower, followee, follow_uri, state, with_replies, md5(follower || ':' || followee)::uuid::text FROM mk_federated_follows
ON CONFLICT (follower_id, followee_id) DO NOTHING;

INSERT INTO blocks (blocker_id, blocked_id, created_at)
SELECT blocker, blocked, created FROM mk_blocks ON CONFLICT (blocker_id, blocked_id) DO NOTHING;

INSERT INTO renote_mutes (muter_id, muted_id, created_at)
SELECT muter, muted, created FROM mk_renote_mutes ON CONFLICT (muter_id, muted_id) DO NOTHING;

INSERT INTO mutes (muter_id, muted_id, created_at)
SELECT muter, muted, created FROM mk_mutes ON CONFLICT (muter_id, muted_id) DO NOTHING;

\ir reactions.sql

CREATE TEMP TABLE mk_relationship_checks (kind text, source bigint, verified bigint) ON COMMIT DROP;
INSERT INTO mk_relationship_checks VALUES
('follows', (SELECT count(*) FROM mk.following),
 (SELECT count(*) FROM mk_follows e JOIN follows d ON (d.follower_id, d.followee_id, d.created_at, d.with_replies) = (e.follower, e.followee, e.created, e.with_replies))),
('federated follows', (SELECT count(*) FROM mk_federated_follows),
 (SELECT count(*) FROM mk_federated_follows e JOIN federation_follows d ON (d.follower_id, d.followee_id, d.state, d.with_replies) = (e.follower, e.followee, e.state, e.with_replies) AND d.follow_uri IS NOT DISTINCT FROM e.follow_uri)),
('follow requests', (SELECT count(*) FROM mk.follow_request), (SELECT count(*) FROM mk_follow_requests)),
('blocks', (SELECT count(*) FROM mk.blocking),
 (SELECT count(*) FROM mk_blocks e JOIN blocks d ON (d.blocker_id, d.blocked_id, d.created_at) = (e.blocker, e.blocked, e.created))),
('renote mutes', (SELECT count(*) FROM mk.renote_muting),
 (SELECT count(*) FROM mk_renote_mutes e JOIN renote_mutes d ON (d.muter_id, d.muted_id, d.created_at) = (e.muter, e.muted, e.created))),
('active mutes', (SELECT count(*) FROM mk.muting WHERE "expiresAt" IS NULL OR "expiresAt" > now()),
 (SELECT count(*) FROM mk_mutes e JOIN mutes d ON (d.muter_id, d.muted_id, d.created_at) = (e.muter, e.muted, e.created) WHERE e.expires IS NULL)),
('reactions on imported notes', (SELECT count(*) FROM mk.note_reaction r JOIN mk_note_map n ON n.old = r."noteId"),
 (SELECT count(*) FROM mk_reactions e JOIN reactions d ON (d.note_id, d.account_id, d.emoji, d.created_at) = (e.note, e.account, e.emoji, e.created))),
('local reactions to remote notes', (SELECT count(*) FROM mk_reactions WHERE local_actor AND NOT local_note),
 (SELECT count(*) FROM mk_reactions e JOIN federation_local_reactions d ON (d.note_id, d.account_id, d.emoji) = (e.note, e.account, e.emoji) AND d.activity_uri = current_setting('nyatilake.import_origin') || '/likes/' || e.source_id WHERE e.local_actor AND NOT e.local_note)),
('remote reactions', (SELECT count(*) FROM mk_reactions WHERE NOT local_actor),
 (SELECT count(*) FROM mk_reactions e JOIN federation_reactions d ON (d.note_id, d.actor_id) = (e.note, e.account) AND d.activity_uri IS NULL WHERE NOT e.local_actor));

SELECT kind, source, verified FROM mk_relationship_checks ORDER BY kind;
SELECT local_follower, local_followee, count(*) AS follows FROM mk_follows GROUP BY 1, 2 ORDER BY 1, 2;
SELECT count(*) AS reactions_on_excluded_notes FROM mk.note_reaction r WHERE NOT EXISTS (SELECT FROM mk_note_map n WHERE n.old = r."noteId");
SELECT count(*) AS expired_mutes FROM mk.muting WHERE "expiresAt" <= now();

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_relationship_checks WHERE source <> verified) THEN
        RAISE EXCEPTION 'Misskey relationship counts or contents differ';
    END IF;
    IF EXISTS (SELECT FROM mk_follows f JOIN mk_blocks b ON (b.blocker, b.blocked) IN ((f.followee, f.follower), (f.follower, f.followee))) THEN
        RAISE EXCEPTION 'Misskey source has a follow across a blocked pair';
    END IF;
END $$;
