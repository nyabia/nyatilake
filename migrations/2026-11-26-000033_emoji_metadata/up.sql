ALTER TABLE custom_emojis
    ADD COLUMN license text,
    ADD COLUMN aliases text[] NOT NULL DEFAULT '{}',
    ADD COLUMN sensitive boolean NOT NULL DEFAULT false,
    ADD COLUMN local_only boolean NOT NULL DEFAULT false,
    ADD COLUMN allowed_roles text[] NOT NULL DEFAULT '{}',
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

CREATE INDEX custom_emojis_aliases ON custom_emojis USING gin (aliases);
