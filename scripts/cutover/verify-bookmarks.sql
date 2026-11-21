\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ;
CREATE TEMP TABLE source_bookmarks ON COMMIT DROP AS
SELECT f.id AS favorite, a.id AS owner, n.id AS note,
       CASE WHEN old."localOnly" THEN 'local-only'
            WHEN old.id IS NULL THEN 'missing source'
            WHEN n.id IS NULL AND d.source_id IS NOT NULL THEN 'deferred note'
            WHEN n.id IS NULL THEN 'unmapped note' END AS excluded
FROM mk.note_favorite f
JOIN mk."user" u ON u.id=f."userId" AND u.host IS NULL
LEFT JOIN public.accounts a ON a.host IS NULL AND a.username=u."usernameLower"
LEFT JOIN mk.note old ON old.id=f."noteId"
LEFT JOIN public.notes n ON n.misskey_id=f."noteId"
LEFT JOIN public.misskey_deferred_notes d ON d.source_id=f."noteId";

CREATE TEMP VIEW bookmark_differences AS
WITH expected AS (
    SELECT owner, note, row_number() OVER (PARTITION BY owner ORDER BY favorite COLLATE "C") AS position
    FROM source_bookmarks WHERE excluded IS NULL
), actual AS (
    SELECT account_id AS owner, note_id AS note,
           row_number() OVER (PARTITION BY account_id ORDER BY saved_id COLLATE "C") AS position
    FROM public.bookmarks
)
SELECT * FROM expected FULL JOIN actual USING (owner, note, position)
WHERE expected.note IS NULL OR actual.note IS NULL;

SELECT count(*) AS local_favorites, count(*) FILTER (WHERE excluded IS NULL) AS imported,
       count(*) FILTER (WHERE excluded='local-only') AS local_only,
       count(*) FILTER (WHERE excluded='deferred note') AS deferred,
       count(*) FILTER (WHERE excluded='missing source') AS missing_source
FROM source_bookmarks;
DO $$
BEGIN
    IF EXISTS (SELECT FROM source_bookmarks WHERE owner IS NULL OR excluded='unmapped note')
       OR EXISTS (SELECT FROM bookmark_differences) THEN
        RAISE EXCEPTION 'Imported bookmark ownership, note, or relative order differs';
    END IF;
END $$;
ROLLBACK;
