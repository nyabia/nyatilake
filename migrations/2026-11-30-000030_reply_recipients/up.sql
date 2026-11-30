ALTER TABLE notes ADD COLUMN reply_recipient_ids text[];
ALTER TABLE notes ADD CONSTRAINT notes_reply_recipient_ids_check CHECK (
    reply_recipient_ids IS NULL OR (
        visibility <> 'specified'
        AND cardinality(reply_recipient_ids) <= 32
        AND array_position(reply_recipient_ids, NULL::text) IS NULL
    )
);
CREATE INDEX accounts_reply_handle_lookup ON accounts (lower(username), lower(host));
