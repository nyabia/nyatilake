CREATE UNIQUE INDEX note_poll_votes_once ON note_poll_votes(note_id,account_id,choice);
DROP INDEX note_poll_votes_viewer;
ALTER TABLE note_polls ADD COLUMN remote_updated_at timestamptz;
CREATE TABLE poll_deadlines (
    note_id text PRIMARY KEY REFERENCES note_polls(note_id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX poll_deadlines_due ON poll_deadlines(expires_at);
CREATE FUNCTION schedule_poll_deadline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.expires_at > now() THEN
        INSERT INTO poll_deadlines VALUES (NEW.note_id,NEW.expires_at)
        ON CONFLICT (note_id) DO UPDATE SET expires_at=excluded.expires_at;
    ELSE
        DELETE FROM poll_deadlines WHERE note_id=NEW.note_id;
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER poll_deadline AFTER INSERT OR UPDATE OF expires_at ON note_polls
    FOR EACH ROW EXECUTE FUNCTION schedule_poll_deadline();
INSERT INTO poll_deadlines SELECT note_id,expires_at FROM note_polls WHERE expires_at>now();
