CREATE TABLE note_redrafts (
    source_id text PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    request_id text NOT NULL,
    replacement_id text UNIQUE REFERENCES notes(id),
    keep_media_until timestamptz,
    CHECK (replacement_id IS NOT NULL OR keep_media_until IS NOT NULL),
    CHECK (source_id <> replacement_id)
);
CREATE INDEX note_redrafts_media_hold_idx ON note_redrafts(keep_media_until)
    WHERE replacement_id IS NULL;
