ALTER TABLE site_settings ADD COLUMN short_name text NOT NULL DEFAULT ''
    CHECK (char_length(short_name) <= 24);
