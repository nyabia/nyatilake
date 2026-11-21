\set ON_ERROR_STOP on
\set VERBOSITY terse
\set SHOW_CONTEXT never
BEGIN;
SET LOCAL search_path = pg_temp, public, pg_catalog;
SET LOCAL timezone = 'UTC';
SELECT pg_advisory_xact_lock(5645617725470100001);
\ir import-misskey/identifiers.sql
\ir import-misskey/profiles.sql
SELECT kind,count(*) AS original_references FROM misskey_profile_assets GROUP BY kind ORDER BY kind;
COMMIT;
