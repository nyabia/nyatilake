CREATE TABLE extension_registry (
    singleton boolean PRIMARY KEY CHECK (singleton),
    generation bigint NOT NULL CHECK (generation >= 0)
);
INSERT INTO extension_registry (singleton, generation) VALUES (true, 0);

CREATE TABLE extension_wasm (
    digest text PRIMARY KEY CHECK (digest ~ '^[0-9a-f]{64}$'),
    bytes bytea NOT NULL CHECK (octet_length(bytes) BETWEEN 1 AND 8388608)
);

CREATE TABLE extension_version_pins (
    id text NOT NULL,
    version text NOT NULL,
    digest text NOT NULL CHECK (digest ~ '^[0-9a-f]{64}$'),
    PRIMARY KEY (id, version)
);

-- Shared profile values survive a package's last active declaration.
CREATE TABLE extension_property_kinds (
    iri text PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('boolean', 'string'))
);

CREATE TABLE extension_property_terms (
    term text PRIMARY KEY,
    iri text NOT NULL REFERENCES extension_property_kinds(iri)
);

CREATE TABLE extension_packages (
    id text PRIMARY KEY,
    digest text NOT NULL UNIQUE CHECK (digest ~ '^[0-9a-f]{64}$'),
    manifest jsonb NOT NULL,
    approved text[] NOT NULL,
    enabled boolean NOT NULL,
    generation bigint NOT NULL CHECK (generation >= 0),
    server_wasm text REFERENCES extension_wasm(digest),
    web_wasm text REFERENCES extension_wasm(digest)
);
