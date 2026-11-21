CREATE INDEX notes_active_renotes ON notes(author_id, renote_of, id DESC)
    WHERE pure_renote AND deleted_at IS NULL;
CREATE UNIQUE INDEX notes_native_renote_once ON notes(author_id, renote_of)
    WHERE pure_renote AND deleted_at IS NULL AND request_id LIKE 'renote-local:%';
