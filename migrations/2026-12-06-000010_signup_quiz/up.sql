CREATE TABLE signup_quiz_challenges (
    id TEXT PRIMARY KEY,
    policy_revision TEXT NOT NULL,
    questions JSONB NOT NULL,
    answers JSONB NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ
);

CREATE INDEX signup_quiz_challenges_expires_at_idx
    ON signup_quiz_challenges (expires_at);
