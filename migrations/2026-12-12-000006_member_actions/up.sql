CREATE TABLE member_actions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    target_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    actor_id text NOT NULL REFERENCES accounts(id),
    action text NOT NULL CHECK (action IN ('suspend', 'restore', 'sign-out')),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (target_id <> actor_id)
);
CREATE INDEX member_actions_target_history ON member_actions (target_id, id DESC);
