DROP FUNCTION login_budget_cleanup();
DROP FUNCTION login_budget_finish(smallint, bytea, bigint, boolean);
DROP FUNCTION login_budget_reserve(smallint, bytea);
DROP FUNCTION login_budget_key_secret();
DROP TABLE login_budget_leases;
DROP TABLE login_budget_keys;
DROP TABLE login_budget_secret;
