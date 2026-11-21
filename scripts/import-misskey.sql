\set ON_ERROR_STOP on
\set VERBOSITY terse
\set SHOW_CONTEXT never
\if :{?public_origin}
\else
    DO $$ BEGIN RAISE EXCEPTION 'Set public_origin to the original instance HTTPS origin'; END $$;
\endif
BEGIN;
SET LOCAL search_path = pg_temp, public, pg_catalog;
SET LOCAL timezone = 'UTC';
SELECT set_config('nyatilake.import_origin', :'public_origin', true) IS NOT NULL AS origin_set \gset
SELECT pg_advisory_xact_lock(5645617725470100001);
SELECT id FROM public.site_settings WHERE id FOR UPDATE;
LOCK TABLE public.accounts IN ACCESS EXCLUSIVE MODE;
DO $$
BEGIN
    IF current_setting('nyatilake.import_origin') !~ '^https://[a-z0-9.-]+(:[0-9]+)?$' THEN
        RAISE EXCEPTION 'Expected an HTTPS origin with no path';
    END IF;
    IF EXISTS (SELECT 1 FROM public.accounts)
        OR EXISTS (SELECT 1 FROM public.federation_deliveries)
        OR EXISTS (SELECT 1 FROM public.outbox) THEN
        RAISE EXCEPTION 'Import requires a freshly migrated, offline destination';
    END IF;
END
$$;
\ir import-misskey/identifiers.sql
\ir import-misskey/accounts.sql
\ir import-misskey/site.sql
\ir import-misskey/instances.sql
\ir import-misskey/auth.sql
\ir import-misskey/bulk-keys.sql
CREATE TEMP VIEW mk_import_notes AS SELECT * FROM mk.note;
\ir import-misskey/notes.sql
\ir import-misskey/relationships.sql
\ir import-misskey/media.sql
\ir import-misskey/profiles.sql
\ir import-misskey/remote-attachments.sql
SELECT format('ALTER TABLE %s ADD CONSTRAINT %I %s', target, name, definition) FROM mk_bulk_keys \gexec
\ir import-misskey/verify.sql
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM public.federation_deliveries)
       OR EXISTS (SELECT 1 FROM public.outbox)
       OR EXISTS (SELECT 1 FROM public.sessions) THEN
        RAISE EXCEPTION 'Unexpected outbound work or active session after import';
    END IF;
END
$$;
COMMIT;
