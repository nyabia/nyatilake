ALTER TABLE notes DROP CONSTRAINT notes_visibility_check,
    ADD CONSTRAINT notes_visibility_check CHECK (
        visibility IN ('public','home','followers') OR (visibility='specified' AND misskey_id IS NOT NULL)
    );
CREATE TABLE misskey_unmapped_recipients (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    source_user_id TEXT NOT NULL,
    PRIMARY KEY(note_id, source_user_id)
);
