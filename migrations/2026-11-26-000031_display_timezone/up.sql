ALTER TABLE site_settings ADD COLUMN display_timezone text NOT NULL DEFAULT 'UTC'
    CHECK (octet_length(display_timezone) BETWEEN 1 AND 64);
