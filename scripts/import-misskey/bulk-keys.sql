CREATE TEMP TABLE mk_bulk_keys ON COMMIT DROP AS
SELECT conrelid::regclass AS target, conname AS name, pg_get_constraintdef(oid) AS definition
FROM pg_constraint
WHERE contype='f' AND conrelid IN ('public.notes'::regclass, 'public.federation_objects'::regclass);
SELECT format('ALTER TABLE %s DROP CONSTRAINT %I', target, name) FROM mk_bulk_keys \gexec
