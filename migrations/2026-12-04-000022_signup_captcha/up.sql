CREATE TABLE signup_captcha_settings (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    revision TEXT NOT NULL,
    package_id TEXT,
    package_digest TEXT,
    site_key TEXT,
    CHECK (
        (package_id IS NULL AND package_digest IS NULL AND site_key IS NULL)
        OR (package_id IS NOT NULL AND package_digest IS NOT NULL AND site_key IS NOT NULL)
    )
);

INSERT INTO signup_captcha_settings (revision) VALUES ('00000000-0000-0000-0000-000000000000');
