DROP TABLE misskey_unmapped_recipients;
ALTER TABLE notes DROP CONSTRAINT notes_visibility_check,
    ADD CONSTRAINT notes_visibility_check CHECK (visibility IN ('public','home','followers'));
