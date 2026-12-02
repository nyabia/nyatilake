ALTER TABLE account_appearance
    ADD COLUMN mobile_primary_feed TEXT NOT NULL DEFAULT 'home'
    CHECK (mobile_primary_feed IN ('home', 'local', 'social'));
