ALTER TABLE media ADD COLUMN note_position integer CHECK (note_position > 0);
