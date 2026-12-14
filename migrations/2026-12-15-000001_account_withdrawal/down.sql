DO $$
BEGIN
    IF EXISTS (SELECT FROM accounts WHERE withdrawn_at IS NOT NULL) THEN
        RAISE EXCEPTION 'cannot roll back account withdrawal with reserved usernames';
    END IF;
END;
$$;

DROP TRIGGER preserve_withdrawn_account ON accounts;
DROP FUNCTION preserve_withdrawn_account();
ALTER TABLE accounts DROP CONSTRAINT accounts_withdrawn_credentials, DROP COLUMN withdrawn_at;
