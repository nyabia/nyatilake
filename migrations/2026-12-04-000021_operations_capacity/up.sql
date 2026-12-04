CREATE TABLE operations_nodes (
    node_id text PRIMARY KEY, role text NOT NULL CHECK (role IN ('web','worker','all')),
    observed_at timestamptz NOT NULL, scheduler_ms bigint NOT NULL,
    pool_used integer NOT NULL, pool_limit integer NOT NULL, pool_waiting integer NOT NULL,
    parallelism integer NOT NULL, resident_kib bigint, cpu_percent integer CHECK (cpu_percent BETWEEN 0 AND 100)
);
CREATE INDEX operations_nodes_expiry ON operations_nodes(observed_at);
CREATE TABLE operations_activity (
    account_id text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    seen_at timestamptz NOT NULL
);
CREATE INDEX operations_activity_recent ON operations_activity(seen_at);
CREATE FUNCTION operations_activity_due(subject text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (SELECT FROM operations_activity WHERE account_id = subject AND seen_at > statement_timestamp() - interval '1 minute')
$$;
CREATE FUNCTION operations_touch(subject text) RETURNS boolean LANGUAGE sql VOLATILE AS $$
    WITH touched AS (INSERT INTO operations_activity VALUES (subject, statement_timestamp())
        ON CONFLICT (account_id) DO UPDATE SET seen_at = excluded.seen_at
        WHERE operations_activity.seen_at <= excluded.seen_at - interval '1 minute' RETURNING 1)
    SELECT EXISTS (SELECT FROM touched)
$$;
CREATE TABLE operations_sample (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton), observed_at timestamptz NOT NULL DEFAULT 'epoch',
    last_tick timestamptz NOT NULL DEFAULT 'epoch',
    active_users bigint NOT NULL DEFAULT 0, queue_depth bigint NOT NULL DEFAULT 0, queue_age bigint NOT NULL DEFAULT 0
);
INSERT INTO operations_sample(singleton) VALUES (true);
CREATE TABLE operations_policy (
    package_id text PRIMARY KEY REFERENCES extension_packages(id) ON DELETE CASCADE,
    users_per_web integer NOT NULL CHECK (users_per_web BETWEEN 1 AND 1000000),
    jobs_per_worker integer NOT NULL CHECK (jobs_per_worker BETWEEN 1 AND 1000000),
    max_age_seconds integer NOT NULL CHECK (max_age_seconds BETWEEN 1 AND 86400),
    evaluated_generation bigint, allowed boolean NOT NULL DEFAULT false, reason text NOT NULL DEFAULT 'warming',
    cool_since timestamptz, valid_until timestamptz NOT NULL DEFAULT '-infinity',
    user_limit bigint NOT NULL DEFAULT 0
);
CREATE VIEW operations_active_policy AS
    SELECT p.*, e.generation FROM operations_policy p JOIN extension_packages e ON e.id = p.package_id
    WHERE e.enabled AND 'registration-capacity' = ANY(e.approved)
      AND e.manifest->'operations' ? 'registration.capacity/v1' AND e.manifest->'capabilities' ? 'registration-capacity';
CREATE VIEW operations_node_health AS
    SELECT n.*, observed_at > statement_timestamp() - interval '35 seconds' AS fresh,
        coalesce(cpu_percent < 90, true) AND scheduler_ms < 1000 AND pool_waiting = 0 AND pool_used < pool_limit AS responsive
    FROM operations_nodes n;
CREATE FUNCTION operations_capacity_open() RETURNS boolean LANGUAGE sql VOLATILE AS $$
    SELECT NOT EXISTS (SELECT FROM operations_active_policy
        WHERE allowed IS FALSE OR evaluated_generation IS DISTINCT FROM generation OR valid_until <= clock_timestamp())
$$;
-- The catalog and manual site setting are locked by the registration transaction.
-- Lock rules in one order and reserve headroom against committed activity, even between samples.
CREATE FUNCTION operations_admit() RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$
DECLARE ceiling bigint;
BEGIN
    PERFORM p.package_id FROM operations_policy p JOIN operations_active_policy a USING(package_id)
        ORDER BY p.package_id FOR UPDATE OF p;
    IF NOT operations_capacity_open() THEN RETURN false; END IF;
    SELECT min(user_limit) INTO ceiling FROM operations_active_policy;
    IF ceiling IS NULL THEN RETURN true; END IF;
    RETURN (SELECT count(*) FROM operations_activity WHERE seen_at > statement_timestamp() - interval '24 hours') < ceiling;
END
$$;
-- Only one replica aggregates per interval. Everything below commits together or expires closed.
CREATE FUNCTION operations_sample_fleet() RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    stamp timestamptz := clock_timestamp(); web_nodes bigint; worker_nodes bigint; expiry timestamptz;
    users_now bigint; jobs bigint; age_sec bigint; p record; limit_users bigint; limit_jobs bigint;
    healthy_since timestamptz; admit boolean; why text;
BEGIN
    PERFORM singleton FROM operations_sample WHERE singleton AND last_tick < stamp - interval '9 seconds' FOR UPDATE SKIP LOCKED;
    IF NOT FOUND THEN RETURN false; END IF;
    UPDATE operations_sample SET last_tick = stamp WHERE singleton;
    DELETE FROM operations_nodes WHERE observed_at <= stamp - interval '24 hours';
    DELETE FROM operations_activity WHERE seen_at <= stamp - interval '25 hours';
    IF NOT EXISTS (SELECT FROM extension_packages e WHERE enabled AND (
        ('registration-capacity' = ANY(approved) AND manifest->'operations' ? 'registration.capacity/v1') OR
        ('admin-node-load' = ANY(approved) AND manifest->'operations' ? 'admin.node-load/v1')
    )) THEN RETURN false; END IF;
    SELECT count(*) FILTER (WHERE role IN ('all','web')), count(*) FILTER (WHERE role IN ('all','worker')),
        min(observed_at) + interval '35 seconds' INTO web_nodes, worker_nodes, expiry
        FROM operations_node_health WHERE fresh AND responsive;
    SELECT count(*) INTO users_now FROM operations_activity WHERE seen_at > stamp - interval '24 hours';
    SELECT sum(depth), greatest(0, floor(extract(epoch FROM stamp - min(oldest))))::bigint INTO jobs, age_sec FROM (
        SELECT count(*) AS depth, min(created_at) AS oldest FROM outbox WHERE delivered_at IS NULL
        UNION ALL SELECT count(*), min(next_attempt_at) FROM federation_deliveries
            WHERE delivered_at IS NULL AND failed_at IS NULL AND next_attempt_at <= stamp
    ) q;
    UPDATE operations_sample SET observed_at = stamp, active_users = users_now, queue_depth = jobs, queue_age = age_sec WHERE singleton;
    FOR p IN SELECT a.* FROM operations_active_policy a JOIN operations_policy locked USING (package_id)
             ORDER BY a.package_id FOR UPDATE OF locked LOOP
        limit_users := web_nodes * p.users_per_web; limit_jobs := worker_nodes * p.jobs_per_worker;
        admit := p.allowed AND p.valid_until > stamp AND p.evaluated_generation IS NOT DISTINCT FROM p.generation;
        healthy_since := CASE WHEN p.valid_until > stamp AND p.evaluated_generation IS NOT DISTINCT FROM p.generation THEN p.cool_since END;
        why := CASE WHEN web_nodes = 0 THEN 'no_web' WHEN worker_nodes = 0 THEN 'no_worker'
            WHEN users_now >= limit_users THEN 'users' WHEN jobs >= limit_jobs THEN 'depth'
            WHEN age_sec >= p.max_age_seconds THEN 'age' ELSE NULL END;
        IF why IS NOT NULL THEN admit := false; healthy_since := NULL;
        ELSIF admit THEN why := 'open';
        ELSIF users_now * 5 > limit_users * 4 OR jobs * 5 > limit_jobs * 4 OR age_sec * 5 > p.max_age_seconds * 4 THEN
            why := 'hysteresis'; healthy_since := NULL;
        ELSE
            healthy_since := coalesce(healthy_since, stamp); admit := stamp >= healthy_since + interval '30 seconds';
            why := CASE WHEN admit THEN 'open' ELSE 'warming' END;
        END IF;
        UPDATE operations_policy SET allowed = admit, reason = why, cool_since = healthy_since,
            valid_until = least(stamp + interval '30 seconds', coalesce(expiry, stamp + interval '30 seconds')),
            user_limit = limit_users, evaluated_generation = p.generation WHERE package_id = p.package_id;
    END LOOP;
    RETURN true;
END
$$;
