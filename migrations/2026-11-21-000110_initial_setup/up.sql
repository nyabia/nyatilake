ALTER TABLE site_settings ADD COLUMN initial_setup boolean NOT NULL DEFAULT true;

UPDATE site_settings SET initial_setup = false
WHERE id AND EXISTS (SELECT FROM accounts WHERE host IS NULL);

CREATE FUNCTION consume_initial_setup() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE site_settings SET initial_setup = false WHERE id AND initial_setup;
    RETURN NULL;
END;
$$;

CREATE TRIGGER accounts_consume_initial_setup
AFTER INSERT ON accounts
FOR EACH ROW WHEN (NEW.host IS NULL)
EXECUTE FUNCTION consume_initial_setup();
