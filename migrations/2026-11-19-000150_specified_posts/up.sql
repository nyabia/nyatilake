ALTER TABLE notes DROP CONSTRAINT notes_visibility_check,
    ADD CONSTRAINT notes_visibility_check CHECK (visibility IN ('public','home','followers','specified'));
CREATE INDEX specified_recipient_feed_idx ON misskey_note_recipients(account_id,note_id DESC);
