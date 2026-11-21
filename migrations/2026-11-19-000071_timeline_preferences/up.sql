ALTER TABLE follows ADD COLUMN with_replies boolean NOT NULL DEFAULT true;
ALTER TABLE federation_follows ADD COLUMN with_replies boolean NOT NULL DEFAULT true;
CREATE TABLE renote_mutes (
    muter_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    muted_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (muter_id, muted_id),
    CHECK (muter_id <> muted_id)
);
