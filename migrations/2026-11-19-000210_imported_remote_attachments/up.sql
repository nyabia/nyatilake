ALTER TABLE remote_attachments
    ADD COLUMN imported_sensitive boolean,
    DROP CONSTRAINT remote_attachments_position_check,
    ADD CONSTRAINT remote_attachments_position_check
        CHECK (position >= 1 AND (position <= 4 OR imported_sensitive IS NOT NULL));
