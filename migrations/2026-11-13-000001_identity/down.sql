DROP TABLE mutes;
DROP TABLE blocks;
DROP TABLE note_mentions;
-- Reverting remote identities would discard data; refuse while any remain.
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM accounts WHERE host IS NOT NULL) THEN
        RAISE EXCEPTION 'Remove or migrate remote identities before reverting this migration';
    END IF;
END $$;
DROP INDEX accounts_remote_username_idx;
DROP INDEX accounts_local_username_idx;
ALTER TABLE accounts DROP CONSTRAINT accounts_remote_identity_check;
ALTER TABLE accounts DROP CONSTRAINT accounts_local_username_check;
ALTER TABLE accounts ADD CONSTRAINT accounts_username_key UNIQUE (username);
ALTER TABLE accounts ADD CONSTRAINT accounts_username_check CHECK (username ~ '^[a-z0-9_]{1,32}$');
ALTER TABLE accounts DROP COLUMN host, DROP COLUMN is_suspended, DROP COLUMN is_bot;
