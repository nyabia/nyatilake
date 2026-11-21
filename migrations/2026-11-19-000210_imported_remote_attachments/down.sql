DO $$
BEGIN
    IF EXISTS (SELECT FROM remote_attachments WHERE imported_sensitive IS NOT NULL AND cache_reserved_at IS NOT NULL) THEN
        RAISE EXCEPTION 'Expire the imported remote attachment caches before reverting this migration';
    END IF;
END $$;
DELETE FROM remote_attachments WHERE imported_sensitive IS NOT NULL;
ALTER TABLE remote_attachments
    DROP CONSTRAINT remote_attachments_position_check,
    ADD CONSTRAINT remote_attachments_position_check CHECK (position BETWEEN 1 AND 4),
    DROP COLUMN imported_sensitive;
