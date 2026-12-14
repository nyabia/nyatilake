CREATE TABLE federation_media_grants (
    note_id text NOT NULL,
    account_id text NOT NULL,
    secret bytea NOT NULL DEFAULT sha256(uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid())),
    PRIMARY KEY(note_id,account_id),
    FOREIGN KEY(note_id,account_id) REFERENCES federation_object_recipients(note_id,account_id) ON DELETE CASCADE
);
