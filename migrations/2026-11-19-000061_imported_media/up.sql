CREATE TABLE misskey_media_files (
    old_id text PRIMARY KEY,
    old_owner text,
    owner_id text REFERENCES accounts(id),
    original_url text,
    source_uri text,
    source_url text,
    object_key text,
    thumbnail_url text,
    thumbnail_key text,
    webpublic_url text,
    webpublic_key text,
    media_type text,
    size_bytes bigint,
    md5 text,
    alt text,
    sensitive boolean,
    linked boolean,
    stored_internal boolean
);

CREATE TABLE misskey_note_attachments (
    note_id text NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    position integer NOT NULL CHECK (position > 0),
    file_id text NOT NULL REFERENCES misskey_media_files(old_id),
    PRIMARY KEY (note_id, position)
);
CREATE INDEX misskey_note_attachments_file ON misskey_note_attachments(file_id);

CREATE TABLE misskey_emoji_assets (
    old_id text PRIMARY KEY,
    name text NOT NULL,
    host text,
    original_url text NOT NULL,
    public_url text,
    source_uri text,
    file_id text REFERENCES misskey_media_files(old_id),
    media_type text,
    width integer,
    height integer,
    category text,
    aliases text[] NOT NULL,
    license text,
    local_only boolean NOT NULL,
    sensitive boolean NOT NULL,
    allowed_roles text[] NOT NULL,
    UNIQUE NULLS NOT DISTINCT (name, host)
);
