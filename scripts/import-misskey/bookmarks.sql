CREATE TEMP TABLE mk_bookmarks ON COMMIT DROP AS
WITH favorites AS (
    SELECT f.id, f."noteId", u.id AS account_id,
           row_number() OVER (
               PARTITION BY f."userId", left(f.id, 8) ORDER BY f.id COLLATE "C"
           ) AS within_millisecond
    FROM mk.note_favorite f
    JOIN mk_user_map u ON u.old = f."userId"
    JOIN public.accounts a ON a.id = u.id AND a.host IS NULL
)
SELECT f.account_id, n.id AS note_id,
       (lpad(to_hex((extract(epoch FROM pg_temp.mk_created(f.id)) * 1000)::bigint), 12, '0') ||
        '70008000' || lpad(to_hex(f.within_millisecond), 12, '0'))::uuid::text AS saved_id
FROM favorites f JOIN mk_note_map n ON n.old = f."noteId";

INSERT INTO public.bookmarks(account_id, note_id, saved_id)
SELECT account_id, note_id, saved_id FROM mk_bookmarks
ON CONFLICT (account_id, note_id) DO NOTHING;

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_bookmarks m LEFT JOIN public.bookmarks b USING (account_id, note_id)
               WHERE b.saved_id IS DISTINCT FROM m.saved_id) THEN
        RAISE EXCEPTION 'Misskey favorite ownership, note or saved order differs';
    END IF;
END $$;
SELECT count(*) AS verified_bookmarks FROM mk_bookmarks;
