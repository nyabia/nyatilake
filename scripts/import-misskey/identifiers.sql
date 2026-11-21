CREATE FUNCTION pg_temp.mk_created(source_id text) RETURNS timestamptz
LANGUAGE plpgsql IMMUTABLE STRICT PARALLEL SAFE AS $$
DECLARE
    ms bigint := 0;
    digit integer;
BEGIN
    IF source_id !~ '^([0-9a-z]{10}|[0-9a-z]{16})$' THEN
        RAISE EXCEPTION 'Unsupported Misskey ID format';
    END IF;
    FOR offset_index IN 1..8 LOOP
        digit := strpos('0123456789abcdefghijklmnopqrstuvwxyz', substr(source_id, offset_index, 1)) - 1;
        ms := ms * 36 + digit;
    END LOOP;
    RETURN to_timestamp((946684800000 + ms)::double precision / 1000);
END
$$;

CREATE FUNCTION pg_temp.mk_id(kind text, source_id text, created timestamptz) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT (lpad(to_hex(floor(extract(epoch FROM created) * 1000)::bigint), 12, '0') ||
            '7' || left(digest_hex, 3) || '8' || substr(digest_hex, 4, 15))::uuid::text
    FROM (SELECT encode(sha256(convert_to(kind || ':' || source_id, 'UTF8')), 'hex') AS digest_hex) AS source
$$;
