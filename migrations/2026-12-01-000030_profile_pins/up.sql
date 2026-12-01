CREATE TABLE profile_pins (
    owner_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 5),
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    PRIMARY KEY (owner_id, position),
    UNIQUE (note_id)
);

CREATE TABLE federation_featured (
    account_id TEXT PRIMARY KEY REFERENCES federation_actors(account_id) ON DELETE CASCADE,
    collection_uri TEXT NOT NULL,
    revision TEXT NOT NULL,
    initialized BOOLEAN NOT NULL DEFAULT false,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE federation_receipts ADD COLUMN featured_removed_object TEXT;
CREATE INDEX federation_featured_removals_idx
    ON federation_receipts (actor_id, featured_removed_object, received_at DESC)
    WHERE featured_removed_object IS NOT NULL;
CREATE INDEX federation_actor_key_lookup_idx ON federation_actors USING hash (public_key_id)
    WHERE public_key_id IS NOT NULL;
