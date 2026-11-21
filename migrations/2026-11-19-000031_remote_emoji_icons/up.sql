CREATE TABLE IF NOT EXISTS remote_reaction_emojis (
    reaction_key TEXT PRIMARY KEY,
    icon_id TEXT NOT NULL UNIQUE,
    icon_url TEXT NOT NULL
);
