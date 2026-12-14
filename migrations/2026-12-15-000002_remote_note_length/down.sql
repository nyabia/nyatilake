-- Refuse the downgrade if longer remote notes remain; do not truncate or delete posts.
ALTER TABLE notes DROP CONSTRAINT notes_text_check,
    ADD CONSTRAINT notes_text_check CHECK (misskey_id IS NOT NULL OR char_length(text) <= 5000);
