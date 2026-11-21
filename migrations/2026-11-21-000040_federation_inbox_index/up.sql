CREATE INDEX federation_actors_inbox_idx ON federation_actors USING hash(inbox_uri);
CREATE INDEX federation_actors_shared_inbox_idx ON federation_actors USING hash(shared_inbox_uri);
