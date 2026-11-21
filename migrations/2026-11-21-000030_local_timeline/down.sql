DROP INDEX notes_local_public_page_idx;
DROP TRIGGER note_author_origin_on_change ON notes;
DROP TRIGGER note_author_origin_on_insert ON notes;
DROP FUNCTION set_note_author_origin();
ALTER TABLE notes DROP CONSTRAINT notes_author_origin_fkey,
    DROP COLUMN local_author,
    ADD CONSTRAINT notes_author_id_fkey FOREIGN KEY (author_id) REFERENCES accounts (id);
ALTER TABLE accounts DROP CONSTRAINT accounts_id_local_origin_key, DROP COLUMN local_origin;
