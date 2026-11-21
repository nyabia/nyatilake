CREATE TABLE note_history (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    title TEXT,
    source_visibility TEXT
);
CREATE TABLE note_polls (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    choices TEXT[] NOT NULL,
    votes INTEGER[] NOT NULL,
    multiple BOOLEAN NOT NULL,
    expires_at TIMESTAMPTZ,
    CHECK (cardinality(choices)>0 AND cardinality(choices)=cardinality(votes)
           AND array_position(choices,NULL) IS NULL AND array_position(votes,NULL) IS NULL AND 0<=ALL(votes))
);
CREATE TABLE note_poll_votes (
    source_id TEXT PRIMARY KEY,
    note_id TEXT NOT NULL REFERENCES note_polls(note_id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    choice INTEGER NOT NULL CHECK(choice>=0)
);
CREATE INDEX note_poll_votes_viewer ON note_poll_votes(note_id,account_id,choice);
