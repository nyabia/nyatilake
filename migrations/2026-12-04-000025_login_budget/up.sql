CREATE TABLE login_budget_secret (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    secret bytea NOT NULL DEFAULT sha256(uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid()))
        CHECK (octet_length(secret) = 32)
);
INSERT INTO login_budget_secret DEFAULT VALUES;

-- Separate namespaces and physical quotas for password handles and verified OTP accounts.
CREATE TABLE login_budget_keys (
    stage smallint NOT NULL CHECK (stage IN (0, 1)),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    shard smallint GENERATED ALWAYS AS (get_byte(digest, 0)::smallint) STORED,
    failures integer NOT NULL DEFAULT 0 CHECK (failures BETWEEN 0 AND 5),
    window_until timestamptz NOT NULL DEFAULT '-infinity',
    expires_at timestamptz NOT NULL DEFAULT '-infinity',
    PRIMARY KEY (stage, digest)
);
CREATE INDEX login_budget_shard_expiry ON login_budget_keys (stage, shard, expires_at);
CREATE INDEX login_budget_expiry ON login_budget_keys (expires_at);

CREATE TABLE login_budget_leases (
    stage smallint NOT NULL,
    digest bytea NOT NULL,
    id bigint GENERATED ALWAYS AS IDENTITY,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (stage, digest, id),
    FOREIGN KEY (stage, digest) REFERENCES login_budget_keys (stage, digest) ON DELETE CASCADE
);

CREATE FUNCTION login_budget_key_secret() RETURNS bytea LANGUAGE sql STABLE AS $$
    SELECT secret FROM login_budget_secret WHERE singleton
$$;

-- Positive lease id on admission, negative Retry-After seconds on refusal. No transaction
-- or connection is held during hashing. Five failures OR live leases exhaust the budget.
CREATE FUNCTION login_budget_reserve(bucket_stage smallint, bucket_digest bytea)
RETURNS bigint LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    bucket_shard integer := get_byte(bucket_digest, 0);
    bucket login_budget_keys%ROWTYPE;
    stamp timestamptz;
    key_count bigint;
    oldest timestamptz;
    pending bigint;
    lease_id bigint;
    lease_until timestamptz;
BEGIN
    -- One short lock per stage/shard also serializes creation at the cardinality ceiling.
    PERFORM pg_advisory_xact_lock(1846558919, bucket_stage * 256 + bucket_shard);
    SELECT * INTO bucket FROM login_budget_keys
        WHERE stage = bucket_stage AND digest = bucket_digest FOR UPDATE;
    stamp := clock_timestamp();
    IF NOT FOUND THEN
        SELECT count(*) INTO key_count FROM login_budget_keys
            WHERE stage = bucket_stage AND shard = bucket_shard;
        IF key_count >= 128 THEN
            DELETE FROM login_budget_keys
                WHERE stage = bucket_stage AND shard = bucket_shard AND expires_at <= stamp;
            SELECT count(*), min(expires_at) INTO key_count, oldest FROM login_budget_keys
                WHERE stage = bucket_stage AND shard = bucket_shard;
            IF key_count >= 128 THEN
                RETURN -greatest(1, least(60, ceil(extract(epoch FROM oldest - stamp))::bigint));
            END IF;
        END IF;
        INSERT INTO login_budget_keys (stage, digest) VALUES (bucket_stage, bucket_digest)
            RETURNING * INTO bucket;
    END IF;

    IF bucket.window_until <= stamp THEN
        bucket.failures := 0;
        bucket.window_until := '-infinity';
    ELSIF bucket.failures = 5 THEN
        RETURN -greatest(1, ceil(extract(epoch FROM bucket.window_until - stamp))::bigint);
    END IF;

    DELETE FROM login_budget_leases
        WHERE stage = bucket_stage AND digest = bucket_digest AND expires_at <= stamp;
    SELECT count(*), max(expires_at) INTO pending, oldest FROM login_budget_leases
        WHERE stage = bucket_stage AND digest = bucket_digest;
    IF bucket.failures + pending >= 5 THEN
        RETURN -1; -- Work is in progress, not a new cooldown.
    END IF;
    lease_until := stamp + interval '30 seconds';
    INSERT INTO login_budget_leases (stage, digest, expires_at)
        VALUES (bucket_stage, bucket_digest, lease_until) RETURNING id INTO lease_id;
    UPDATE login_budget_keys SET failures = bucket.failures, window_until = bucket.window_until,
        expires_at = greatest(bucket.window_until, oldest, lease_until)
        WHERE stage = bucket_stage AND digest = bucket_digest;
    RETURN lease_id;
END
$$;

-- Zero if settled normally; 1 for a missing/expired lease. A negative value marks a newly
-- committed cooldown (absolute value is Retry-After). Denied retries never move its deadline.
CREATE FUNCTION login_budget_finish(bucket_stage smallint, bucket_digest bytea, lease_id bigint, verified boolean)
RETURNS integer LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    bucket login_budget_keys%ROWTYPE;
    stamp timestamptz;
    lease_until timestamptz;
    pending_until timestamptz;
    retry integer := 0;
BEGIN
    PERFORM pg_advisory_xact_lock(1846558919, bucket_stage * 256 + get_byte(bucket_digest, 0));
    SELECT * INTO bucket FROM login_budget_keys
        WHERE stage = bucket_stage AND digest = bucket_digest FOR UPDATE;
    stamp := clock_timestamp();
    DELETE FROM login_budget_leases WHERE stage = bucket_stage AND digest = bucket_digest AND id = lease_id
        RETURNING expires_at INTO lease_until;
    IF NOT FOUND OR lease_until <= stamp THEN
        RETURN 1;
    END IF;

    IF verified OR bucket.window_until <= stamp THEN
        bucket.failures := 0;
        bucket.window_until := '-infinity';
    END IF;
    IF NOT verified THEN
        bucket.failures := bucket.failures + 1;
        IF bucket.failures = 5 THEN
            bucket.window_until := stamp + interval '60 seconds';
            retry := -60;
        ELSIF bucket.failures = 1 THEN
            bucket.window_until := stamp + interval '5 minutes';
        END IF;
    END IF;

    SELECT max(expires_at) INTO pending_until FROM login_budget_leases
        WHERE stage = bucket_stage AND digest = bucket_digest AND expires_at > stamp;
    IF bucket.failures = 0 AND pending_until IS NULL THEN
        DELETE FROM login_budget_keys WHERE stage = bucket_stage AND digest = bucket_digest;
    ELSE
        UPDATE login_budget_keys SET failures = bucket.failures, window_until = bucket.window_until,
            expires_at = greatest(bucket.window_until, pending_until)
            WHERE stage = bucket_stage AND digest = bucket_digest;
    END IF;
    RETURN retry;
END
$$;

CREATE FUNCTION login_budget_cleanup() RETURNS integer LANGUAGE sql VOLATILE AS $$
    WITH expired AS (
        SELECT stage, digest FROM login_budget_keys WHERE expires_at <= statement_timestamp()
        ORDER BY expires_at LIMIT 512 FOR UPDATE SKIP LOCKED
    ), cleaned AS (
        DELETE FROM login_budget_keys k USING expired e
        WHERE k.stage = e.stage AND k.digest = e.digest RETURNING 1
    )
    SELECT count(*)::integer FROM cleaned
$$;
