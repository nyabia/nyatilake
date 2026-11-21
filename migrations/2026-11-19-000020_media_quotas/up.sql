ALTER TABLE site_settings ADD COLUMN default_media_quota_bytes BIGINT
    CHECK (default_media_quota_bytes >= 0);
UPDATE site_settings
   SET default_media_quota_bytes = NULLIF(current_setting('nyatilake.initial_media_quota_bytes', true), '')::bigint;
ALTER TABLE accounts ADD COLUMN media_quota_unlimited BOOLEAN NOT NULL DEFAULT FALSE,
    ADD CHECK (NOT media_quota_unlimited OR media_quota_bytes IS NULL);
