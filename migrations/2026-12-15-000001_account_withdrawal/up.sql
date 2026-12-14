ALTER TABLE accounts ADD COLUMN withdrawn_at timestamptz,
    ADD CONSTRAINT accounts_withdrawn_credentials CHECK (
        withdrawn_at IS NULL OR (host IS NULL AND NOT is_admin AND password_hash = '!')
    );

CREATE FUNCTION preserve_withdrawn_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'cannot delete a withdrawn account' USING ERRCODE = '23514';
    END IF;
    IF (NEW.id, NEW.username, NEW.withdrawn_at) IS DISTINCT FROM
       (OLD.id, OLD.username, OLD.withdrawn_at) THEN
        RAISE EXCEPTION 'cannot change the identity of a withdrawn account' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

-- Keeping the original row reserves the local username and preserves existing references.
CREATE TRIGGER preserve_withdrawn_account
    BEFORE DELETE OR UPDATE OF id, username, withdrawn_at ON accounts
    FOR EACH ROW WHEN (OLD.withdrawn_at IS NOT NULL)
    EXECUTE FUNCTION preserve_withdrawn_account();
