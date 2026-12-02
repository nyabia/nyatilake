ALTER TABLE site_settings ADD COLUMN rule_entries JSONB NOT NULL DEFAULT '[]'::jsonb;
