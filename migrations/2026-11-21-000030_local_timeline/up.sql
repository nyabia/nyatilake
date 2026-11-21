ALTER TABLE accounts ADD COLUMN local_origin boolean GENERATED ALWAYS AS (host IS NULL) STORED NOT NULL,
    ADD CONSTRAINT accounts_id_local_origin_key UNIQUE (id, local_origin);

ALTER TABLE notes ADD COLUMN local_author boolean NOT NULL DEFAULT false;
UPDATE notes n SET local_author = true
FROM accounts a WHERE a.id = n.author_id AND a.local_origin;
ALTER TABLE notes ALTER COLUMN local_author DROP DEFAULT,
    DROP CONSTRAINT notes_author_id_fkey,
    ADD CONSTRAINT notes_author_origin_fkey FOREIGN KEY (author_id, local_author)
        REFERENCES accounts (id, local_origin) ON UPDATE CASCADE;

CREATE FUNCTION set_note_author_origin() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    SELECT a.local_origin INTO STRICT NEW.local_author FROM accounts a WHERE a.id = NEW.author_id FOR SHARE;
    RETURN NEW;
END;
$$;
CREATE TRIGGER note_author_origin_on_insert BEFORE INSERT ON notes
    FOR EACH ROW WHEN (NEW.local_author IS NULL) EXECUTE FUNCTION set_note_author_origin();
CREATE TRIGGER note_author_origin_on_change BEFORE UPDATE OF author_id ON notes
    FOR EACH ROW WHEN (OLD.author_id IS DISTINCT FROM NEW.author_id) EXECUTE FUNCTION set_note_author_origin();

CREATE INDEX notes_local_public_page_idx ON notes (id DESC)
    WHERE local_author AND visibility = 'public' AND deleted_at IS NULL;
