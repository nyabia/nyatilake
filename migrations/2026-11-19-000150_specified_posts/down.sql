ALTER TABLE notes DROP CONSTRAINT notes_visibility_check,
    ADD CONSTRAINT notes_visibility_check CHECK (visibility IN ('public','home','followers') OR (visibility='specified' AND misskey_id IS NOT NULL));
DROP INDEX specified_recipient_feed_idx;
