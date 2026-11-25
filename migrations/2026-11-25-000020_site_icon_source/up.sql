ALTER TABLE federation_site_profiles ADD COLUMN icon_source text CHECK (octet_length(icon_source) <= 2048);
