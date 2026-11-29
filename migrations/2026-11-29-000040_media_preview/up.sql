ALTER TABLE media
    ADD COLUMN preview_storage_key text,
    ADD COLUMN preview_size_bytes bigint,
    ADD COLUMN preview_width integer,
    ADD COLUMN preview_height integer;
