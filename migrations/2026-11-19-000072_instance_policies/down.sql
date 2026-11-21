DROP FUNCTION federation_contact_allowed(text, boolean);
DROP FUNCTION federation_has_rule(text, text);
DROP TABLE federation_suspensions;
DROP TABLE federation_domain_rules;
ALTER TABLE site_settings DROP COLUMN federation_mode;
