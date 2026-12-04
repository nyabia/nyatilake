CREATE TABLE federation_actor_lookup_handles (
    handle_key text PRIMARY KEY,
    actor_uri text NOT NULL REFERENCES federation_actors(actor_uri) ON DELETE CASCADE,
    actor_name text NOT NULL,
    verified_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX federation_actor_lookup_handles_actor_idx ON federation_actor_lookup_handles (actor_uri);
CREATE INDEX federation_actor_lookup_handles_expiry_idx ON federation_actor_lookup_handles (verified_at);
