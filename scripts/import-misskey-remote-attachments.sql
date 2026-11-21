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
SELECT set_config('nyatilake.import_origin', :'public_origin', true) IS NOT NULL AS origin_set \gset
SELECT pg_advisory_xact_lock(5645617725470100001);
DO $$
BEGIN
    IF current_setting('nyatilake.import_origin') !~ '^https://[a-z0-9.-]+(:[0-9]+)?$'
       OR EXISTS(SELECT FROM federation_local_reactions WHERE activity_uri ~ '/likes/[^/]+$'
                 AND NOT starts_with(activity_uri,current_setting('nyatilake.import_origin') || '/likes/')) THEN
        RAISE EXCEPTION 'Expected the original instance HTTPS origin';
    END IF;
END $$;
\ir import-misskey/remote-attachments.sql
COMMIT;
