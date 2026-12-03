ALTER TABLE account_appearance
    DROP CONSTRAINT account_appearance_mobile_primary_feed_check,
    ADD CONSTRAINT account_appearance_mobile_primary_feed_check
    CHECK (mobile_primary_feed IN ('home', 'local', 'social', 'global'));
