DROP TRIGGER accounts_bridge_extension_properties ON accounts;
DROP FUNCTION bridge_account_extension_properties();
ALTER TABLE accounts DROP COLUMN extension_revision, DROP COLUMN extension_properties;
