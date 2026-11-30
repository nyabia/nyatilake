ALTER TABLE account_appearance
    ADD COLUMN default_visibility text
        CHECK (default_visibility IN ('public', 'home', 'followers', 'specified'));
