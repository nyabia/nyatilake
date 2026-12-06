ALTER TABLE signup_quiz_challenges
    ADD COLUMN session_hash TEXT NOT NULL DEFAULT '',
    ADD COLUMN issued_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    ADD COLUMN replaced_at TIMESTAMPTZ,
    ADD COLUMN remaining_refreshes INTEGER NOT NULL DEFAULT 2;

ALTER TABLE signup_quiz_challenges
    ADD CONSTRAINT signup_quiz_challenges_remaining_refreshes_check
        CHECK (remaining_refreshes BETWEEN 0 AND 65535);

CREATE INDEX signup_quiz_challenges_session_revision_issued_idx
    ON signup_quiz_challenges (session_hash, policy_revision, issued_at DESC);
