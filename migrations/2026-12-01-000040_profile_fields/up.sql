ALTER TABLE accounts
    ADD COLUMN profile_fields JSONB NOT NULL DEFAULT '[]',
    ADD COLUMN profile_fields_revision BIGINT NOT NULL DEFAULT 0,
    ADD CONSTRAINT account_profile_fields_limit CHECK (
        jsonb_typeof(profile_fields) = 'array' AND jsonb_array_length(profile_fields) <= 4
    );
