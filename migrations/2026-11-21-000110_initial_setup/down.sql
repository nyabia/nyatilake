DROP TRIGGER accounts_consume_initial_setup ON accounts;
DROP FUNCTION consume_initial_setup();
ALTER TABLE site_settings DROP COLUMN initial_setup;
