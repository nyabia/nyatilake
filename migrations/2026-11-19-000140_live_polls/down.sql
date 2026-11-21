DROP TRIGGER poll_deadline ON note_polls;
DROP FUNCTION schedule_poll_deadline();
DROP TABLE poll_deadlines;
ALTER TABLE note_polls DROP COLUMN remote_updated_at;
CREATE INDEX note_poll_votes_viewer ON note_poll_votes(note_id,account_id,choice);
DROP INDEX note_poll_votes_once;
