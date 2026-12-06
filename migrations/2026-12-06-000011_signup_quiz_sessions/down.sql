DROP INDEX signup_quiz_challenges_session_revision_issued_idx;
ALTER TABLE signup_quiz_challenges
    DROP CONSTRAINT signup_quiz_challenges_remaining_refreshes_check,
    DROP COLUMN remaining_refreshes,
    DROP COLUMN replaced_at,
    DROP COLUMN issued_at,
    DROP COLUMN session_hash;
