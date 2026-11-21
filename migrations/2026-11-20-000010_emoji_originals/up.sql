ALTER TABLE custom_emojis ADD COLUMN storage_key text;
CREATE TABLE emoji_object_cleanup (
    storage_key text PRIMARY KEY,
    remove_after timestamptz NOT NULL DEFAULT now() + interval '1 hour'
);
CREATE INDEX emoji_object_cleanup_due ON emoji_object_cleanup(remove_after);
