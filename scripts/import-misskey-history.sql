\set ON_ERROR_STOP on
\set VERBOSITY terse
\set SHOW_CONTEXT never
\if :{?public_origin}
\else
    \warn 'Set public_origin to the original instance HTTPS origin.'
    \quit 2
\endif
BEGIN;
SET LOCAL search_path = pg_temp, public, pg_catalog;
SET LOCAL timezone = 'UTC';
SELECT set_config('nyatilake.import_origin', :'public_origin', true) IS NOT NULL AS origin_set \gset
SELECT pg_advisory_xact_lock(5645617725470100001);
LOCK TABLE public.misskey_deferred_notes IN SHARE ROW EXCLUSIVE MODE;
SELECT EXISTS (SELECT FROM public.misskey_deferred_notes) AS needed \gset
SELECT EXISTS (SELECT FROM federation_actors WHERE raw_json='{}') AS empty_actors \gset
SELECT :'needed'::boolean OR :'empty_actors'::boolean AS has_work \gset
\if :has_work
\ir import-misskey/identifiers.sql
\endif
\if :empty_actors
DO $$
BEGIN
    IF current_setting('nyatilake.import_origin') !~ '^https://[a-z0-9.-]+(:[0-9]+)?$'
       OR NOT EXISTS(SELECT FROM federation_local_keys WHERE misskey_id IS NOT NULL)
       OR EXISTS(SELECT FROM federation_local_keys k WHERE k.misskey_id IS NOT NULL AND NOT EXISTS(
           SELECT FROM mk."user" u WHERE u.id=k.misskey_id AND u.host IS NULL
             AND pg_temp.mk_id('user',u.id,pg_temp.mk_created(u.id))=k.account_id))
       OR EXISTS(SELECT FROM federation_local_reactions WHERE activity_uri ~ '/likes/[^/]+$'
           AND NOT starts_with(activity_uri,current_setting('nyatilake.import_origin') || '/likes/')) THEN
       RAISE EXCEPTION 'Original actor identities and destination must match';
    END IF;
END $$;
UPDATE federation_actors f SET raw_json=jsonb_build_object('manuallyApprovesFollowers',u."isLocked")
FROM mk."user" u
WHERE f.raw_json='{}' AND f.actor_uri=u.uri AND u.host IS NOT NULL
  AND f.account_id=pg_temp.mk_id('user',u.id,pg_temp.mk_created(u.id));
\endif
\if :needed
CREATE TEMP TABLE mk_user_map (old TEXT PRIMARY KEY,id TEXT NOT NULL UNIQUE) ON COMMIT DROP;
INSERT INTO mk_user_map SELECT u.id,pg_temp.mk_id('user',u.id,pg_temp.mk_created(u.id)) FROM mk."user" u;
ANALYZE mk_user_map;
CREATE TEMP TABLE mk_history_candidates(old TEXT PRIMARY KEY) ON COMMIT DROP;
INSERT INTO mk_history_candidates SELECT source_id FROM public.misskey_deferred_notes;
CREATE TEMP VIEW mk_import_notes AS SELECT n.* FROM mk_history_candidates c JOIN mk.note n ON n.id=c.old;
DO $$
BEGIN
    IF current_setting('nyatilake.import_origin') !~ '^https://[a-z0-9.-]+(:[0-9]+)?$'
      OR EXISTS (SELECT FROM federation_local_reactions WHERE activity_uri ~ '/likes/[^/]+$'
         AND NOT starts_with(activity_uri,current_setting('nyatilake.import_origin') || '/likes/'))
      OR EXISTS (SELECT FROM mk_user_map m LEFT JOIN public.accounts a ON a.id=m.id WHERE a.id IS NULL)
      OR EXISTS (
          SELECT FROM public.misskey_deferred_notes d LEFT JOIN mk.note n ON n.id=d.source_id
          LEFT JOIN mk.poll p ON p."noteId"=d.source_id
          WHERE to_jsonb(n) IS DISTINCT FROM (d.source_note-'poll'-'ballots')
             OR jsonb_strip_nulls(to_jsonb(p)) IS DISTINCT FROM (d.source_note->'poll')
             OR (SELECT jsonb_agg(to_jsonb(v) ORDER BY v.id) FROM mk.poll_vote v WHERE v."noteId"=d.source_id)
                IS DISTINCT FROM (SELECT jsonb_agg(b ORDER BY b->>'id') FROM jsonb_array_elements(d.source_note->'ballots') b)
      )
      OR EXISTS (SELECT FROM mk_history_candidates c JOIN notes n ON n.misskey_id=c.old) THEN
        RAISE EXCEPTION 'The archive, original source and destination identities must match';
    END IF;
END $$;
\ir import-misskey/notes.sql
\ir import-misskey/reactions.sql
\ir import-misskey/media.sql
\ir import-misskey/remote-attachments.sql
DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_history_candidates c LEFT JOIN notes n ON n.misskey_id=c.old
               LEFT JOIN misskey_deferred_notes d ON d.source_id=c.old
               WHERE (n.id IS NULL)=(d.source_id IS NULL)) THEN
       RAISE EXCEPTION 'Historical notes must be active or deferred exactly once';
    END IF;
END $$;
SELECT (SELECT count(*) FROM mk_note_map) AS recovered,
       (SELECT count(*) FROM public.misskey_deferred_notes) AS still_deferred;
\endif
COMMIT;
