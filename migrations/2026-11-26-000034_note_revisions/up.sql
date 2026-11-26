CREATE TABLE note_revisions (
    note_id text NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    revision integer NOT NULL CHECK (revision >= 0),
    revised_at timestamptz NOT NULL,
    body text NOT NULL,
    cw text,
    PRIMARY KEY (note_id, revision)
);

-- Old and new server generations can both perform soft deletion.
CREATE FUNCTION purge_deleted_note_revisions() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM note_revisions WHERE note_id = NEW.id;
    RETURN NULL;
END $$;
CREATE TRIGGER purge_note_revisions AFTER UPDATE OF deleted_at ON notes
    FOR EACH ROW WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION purge_deleted_note_revisions();
