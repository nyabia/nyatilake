CREATE TABLE extension_admin_assets (
    package_id TEXT NOT NULL REFERENCES extension_packages(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (digest ~ '^[0-9a-f]{64}$'),
    bytes BYTEA NOT NULL CHECK (octet_length(bytes) BETWEEN 1 AND 8388608),
    PRIMARY KEY (package_id, path)
);

CREATE TABLE extension_admin_settings (
    package_id TEXT PRIMARY KEY REFERENCES extension_packages(id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    revision BIGINT NOT NULL CHECK (revision >= 0),
    value JSONB NOT NULL
);
