ALTER TABLE remote_cache
    ADD COLUMN preview_storage_key text,
    ADD COLUMN preview_size_bytes bigint,
    ADD CONSTRAINT remote_cache_preview_pair CHECK (
        (preview_storage_key IS NULL AND preview_size_bytes IS NULL) OR
        (preview_storage_key IS NOT NULL AND preview_size_bytes IS NOT NULL
         AND preview_storage_key <> storage_key AND starts_with(preview_storage_key, 'remote-cache/')
         AND mime = 'image/webp' AND preview_size_bytes BETWEEN 1 AND 41943040)
    );

-- Older writers replace only the viewer, and old cleanup workers know only
-- its key. Retire the companion in the same transaction on every write path.
CREATE FUNCTION remote_cache_retire_preview() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF NEW.preview_storage_key = OLD.preview_storage_key THEN
            IF NEW.storage_key = OLD.storage_key THEN
                RETURN NEW;
            END IF;
            NEW.preview_storage_key := NULL;
            NEW.preview_size_bytes := NULL;
        END IF;
        IF NEW.storage_key = OLD.preview_storage_key THEN
            RETURN NEW;
        END IF;
    END IF;

    INSERT INTO emoji_object_cleanup(storage_key)
    SELECT OLD.preview_storage_key WHERE NOT EXISTS (
        SELECT FROM remote_cache WHERE id <> OLD.id
            AND OLD.preview_storage_key IN (storage_key, preview_storage_key)
    ) ON CONFLICT (storage_key) DO UPDATE SET remove_after = EXCLUDED.remove_after;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER remote_cache_retire_preview
BEFORE UPDATE OF storage_key, preview_storage_key OR DELETE ON remote_cache
FOR EACH ROW WHEN (OLD.preview_storage_key IS NOT NULL)
EXECUTE FUNCTION remote_cache_retire_preview();
