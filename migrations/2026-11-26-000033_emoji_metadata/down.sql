DROP INDEX custom_emojis_aliases;
ALTER TABLE custom_emojis
    DROP COLUMN updated_at,
    DROP COLUMN allowed_roles,
    DROP COLUMN local_only,
    DROP COLUMN sensitive,
    DROP COLUMN aliases,
    DROP COLUMN license;
