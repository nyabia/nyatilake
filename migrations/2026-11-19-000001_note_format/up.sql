ALTER TABLE notes ADD COLUMN is_mfm BOOLEAN NOT NULL DEFAULT TRUE;

UPDATE notes n SET is_mfm = FALSE
FROM accounts a
WHERE a.id = n.author_id AND a.host IS NOT NULL
  AND NOT EXISTS (
    SELECT 1 FROM federation_objects o
    WHERE o.note_id = n.id AND jsonb_typeof(o.raw_json -> '_misskey_content') = 'string'
  );
