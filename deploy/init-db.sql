\getenv app_password NYATILAKE_DB_PASSWORD
BEGIN;
CREATE ROLE nyatilake LOGIN PASSWORD :'app_password';
ALTER DATABASE nyatilake OWNER TO nyatilake;
COMMIT;
