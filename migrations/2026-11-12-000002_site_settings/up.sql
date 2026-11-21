CREATE TABLE site_settings (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    name text NOT NULL DEFAULT '',
    description text NOT NULL DEFAULT '',
    rules text NOT NULL DEFAULT '',
    terms text NOT NULL DEFAULT '',
    privacy text NOT NULL DEFAULT ''
);
INSERT INTO site_settings (id) VALUES (true);
