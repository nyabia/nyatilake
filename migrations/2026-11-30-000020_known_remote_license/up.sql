-- Cache only an explicitly queried, nonempty license for an exact original.
-- Keep authoritative imported metadata and retained ActivityPub rows untouched.
CREATE TABLE known_remote_emoji_licenses (
    page_key text NOT NULL CHECK (octet_length(page_key) <= 401),
    icon_url text NOT NULL CHECK (octet_length(icon_url) <= 2048),
    license text NOT NULL,
    PRIMARY KEY (page_key, icon_url)
);
