DO $$ BEGIN
    IF EXISTS (SELECT FROM account_decks WHERE jsonb_path_exists(layout, '$.stacks[*][*] ? (@.kind == "global")')) THEN
        RAISE EXCEPTION 'Replace global deck columns before reverting global timeline support';
    END IF;
END $$;

ALTER TABLE account_appearance
    DROP CONSTRAINT account_appearance_mobile_primary_feed_check,
    ADD CONSTRAINT account_appearance_mobile_primary_feed_check
    CHECK (mobile_primary_feed IN ('home', 'local', 'social'));
