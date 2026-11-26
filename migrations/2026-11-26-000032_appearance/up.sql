CREATE TABLE account_appearance (
    account_id text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    theme text NOT NULL DEFAULT 'light' CHECK (theme IN ('light', 'dark')),
    accent_color text CHECK (accent_color ~ '^#[0-9a-fA-F]{6}$'),
    font_size text NOT NULL DEFAULT 'normal'
        CHECK (font_size IN ('very_small', 'small', 'normal', 'large', 'very_large'))
);
