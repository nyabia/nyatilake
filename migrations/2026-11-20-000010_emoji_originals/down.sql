DO $$ BEGIN
    IF EXISTS (SELECT FROM custom_emojis WHERE storage_key IS NOT NULL) THEN
        RAISE EXCEPTION 'Export registered emoji originals before reverting their storage layout';
    END IF;
END $$;
DROP TABLE emoji_object_cleanup;
ALTER TABLE custom_emojis DROP COLUMN storage_key;
