ALTER TABLE accounts
    ADD COLUMN last_allow_quotes boolean NOT NULL DEFAULT true,
    ADD COLUMN quote_notice_dismissed boolean NOT NULL DEFAULT false;
