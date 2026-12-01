ALTER TABLE extension_packages
    ADD COLUMN deck_widgets jsonb NOT NULL DEFAULT '[]'::jsonb
    CHECK (jsonb_typeof(deck_widgets) = 'array');
