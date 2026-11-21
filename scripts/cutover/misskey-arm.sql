BEGIN;
SET LOCAL search_path=pg_catalog,public;
CREATE SCHEMA misskey_rollback;
REVOKE ALL ON SCHEMA misskey_rollback FROM PUBLIC;
CREATE TABLE misskey_rollback.baseline AS
SELECT k.misskey_id AS source_id, a.id, a.display_name, a.bio
FROM public.accounts a JOIN public.federation_local_keys k ON k.account_id=a.id
WHERE a.host IS NULL AND k.misskey_id IS NOT NULL;
ALTER TABLE misskey_rollback.baseline ADD PRIMARY KEY(id), ADD UNIQUE(source_id);
CREATE TABLE misskey_rollback.window AS SELECT :'fingerprint'::text AS misskey_fingerprint, :'origin'::text AS origin, NULL::text AS schema_fingerprint;
CREATE TABLE misskey_rollback.disallowed(table_name text PRIMARY KEY);
CREATE FUNCTION misskey_rollback.record() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,misskey_rollback AS $$
BEGIN
    IF TG_OP <> 'TRUNCATE' THEN
        IF NOT EXISTS (SELECT FROM changed) THEN RETURN NULL; END IF;
    END IF;
    IF TG_TABLE_NAME='accounts' AND TG_OP='UPDATE' THEN
        IF NOT EXISTS (SELECT FROM changed n FULL JOIN previous o USING(id) LEFT JOIN baseline b ON b.id=n.id
            WHERE n.id IS NULL OR o.id IS NULL OR b.id IS NULL OR n.host IS NOT NULL
               OR to_jsonb(n)-ARRAY['display_name','bio'] IS DISTINCT FROM to_jsonb(o)-ARRAY['display_name','bio']) THEN RETURN NULL; END IF;
    END IF;
    IF TG_TABLE_NAME='outbox' AND TG_OP IN ('INSERT','UPDATE','DELETE') THEN
        IF NOT EXISTS (SELECT FROM changed WHERE event_type <> 'settings.updated') THEN
            IF TG_OP<>'UPDATE' THEN RETURN NULL; END IF;
            IF NOT EXISTS (SELECT FROM previous WHERE event_type <> 'settings.updated') THEN RETURN NULL; END IF;
        END IF;
    END IF;
    INSERT INTO disallowed VALUES(TG_TABLE_NAME) ON CONFLICT DO NOTHING;
    RETURN NULL;
END $$;
CREATE TABLE misskey_rollback.guarded_tables(name text PRIMARY KEY);
INSERT INTO misskey_rollback.guarded_tables
SELECT relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind='r';
DO $$
DECLARE t text;
BEGIN
    IF NOT EXISTS (SELECT FROM misskey_rollback.baseline) OR EXISTS (SELECT FROM public.accounts a LEFT JOIN misskey_rollback.baseline b ON b.id=a.id WHERE a.host IS NULL AND b.id IS NULL)
       OR EXISTS (SELECT FROM public.outbox) OR EXISTS (SELECT FROM public.federation_deliveries)
       OR EXISTS (SELECT FROM public.sessions) OR EXISTS (SELECT FROM public.federation_receipts)
       OR EXISTS (SELECT FROM public.notes n JOIN public.accounts a ON a.id=n.author_id WHERE a.host IS NULL AND n.misskey_id IS NULL)
       THEN RAISE EXCEPTION 'Arm at the verified import before serving clients or delivery'; END IF;
    IF EXISTS (SELECT FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind IN ('f','p','m')) THEN RAISE EXCEPTION 'Unsupported public relation layout'; END IF;
    FOR t IN SELECT name FROM misskey_rollback.guarded_tables WHERE name <> 'sessions' LOOP
        EXECUTE format('CREATE TRIGGER mk_rollback_i AFTER INSERT ON public.%I REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION misskey_rollback.record()', t);
        EXECUTE format('CREATE TRIGGER mk_rollback_u AFTER UPDATE ON public.%I REFERENCING OLD TABLE AS previous NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION misskey_rollback.record()', t);
        EXECUTE format('CREATE TRIGGER mk_rollback_d AFTER DELETE ON public.%I REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION misskey_rollback.record()', t);
        EXECUTE format('CREATE TRIGGER mk_rollback_t AFTER TRUNCATE ON public.%I FOR EACH STATEMENT EXECUTE FUNCTION misskey_rollback.record()', t);
    END LOOP;
END $$;
COMMIT;
