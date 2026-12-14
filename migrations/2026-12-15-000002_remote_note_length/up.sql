-- The old constraint implies the new one for every existing row.
ALTER TABLE notes DROP CONSTRAINT notes_text_check,
    ADD CONSTRAINT notes_text_check CHECK (
        misskey_id IS NOT NULL OR char_length(text) <= CASE WHEN local_author THEN 5000 ELSE 65536 END
    ) NOT VALID;
