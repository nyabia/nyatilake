CREATE TABLE federation_peer_traffic (
    authority text NOT NULL CHECK (length(authority) BETWEEN 1 AND 260 AND authority ~ '^([a-z0-9._-]+|\[[0-9a-f:]+\])(:[0-9]{1,5})?$'),
    direction text NOT NULL CHECK (direction IN ('send', 'receive')),
    success_count bigint NOT NULL DEFAULT 0 CHECK (success_count >= 0),
    temporary_count bigint NOT NULL DEFAULT 0 CHECK (temporary_count >= 0),
    rejected_count bigint NOT NULL DEFAULT 0 CHECK (rejected_count >= 0),
    last_attempt_at timestamptz NOT NULL,
    last_success_at timestamptz,
    last_result text NOT NULL CHECK (last_result IN ('success', 'temporary', 'rejected')),
    last_status integer CHECK (last_status BETWEEN 100 AND 599),
    resend_not_before timestamptz,
    failure_streak integer NOT NULL DEFAULT 0 CHECK (failure_streak BETWEEN 0 AND 12),
    PRIMARY KEY (authority, direction),
    CHECK (resend_not_before IS NULL OR (direction = 'send' AND last_result = 'temporary'))
);
CREATE INDEX federation_peer_recent ON federation_peer_traffic (last_attempt_at DESC, authority, direction);

-- Scheduling hint for stored inbox URLs. This never authenticates or creates a peer.
CREATE FUNCTION federation_peer_uri_authority(uri text) RETURNS text LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT lower(rtrim(parts[2], '.')) || CASE
        WHEN parts[3] IS NULL OR (lower(parts[1]) = 'https' AND parts[3] = ':443')
            OR (lower(parts[1]) = 'http' AND parts[3] = ':80') THEN '' ELSE parts[3] END
    FROM regexp_match(uri, '^(https?)://(\[[0-9a-f:]+\]|[a-z0-9._-]+)(:[0-9]+)?(?:[/?#]|$)', 'i') AS parts
$$;

CREATE FUNCTION federation_peer_backoff(streak integer, retry_seconds integer) RETURNS interval
LANGUAGE sql VOLATILE STRICT AS $$
    SELECT make_interval(secs => least(3600, greatest(retry_seconds, (1 << streak))
        + floor(random() * least(30, 1 + (1 << streak) / 4))::integer))
$$;

-- A result and the fenced delivery update commit together. Already in-flight
-- failures during the same cooldown do not each double its duration.
CREATE FUNCTION federation_peer_sent(peer text, outcome text, status integer, retry_seconds integer) RETURNS boolean
LANGUAGE sql VOLATILE AS $$
    INSERT INTO federation_peer_traffic AS p (authority, direction, success_count, temporary_count, rejected_count,
        last_attempt_at, last_success_at, last_result, last_status, failure_streak, resend_not_before)
    VALUES (peer, 'send', (outcome = 'success')::int, (outcome = 'temporary')::int, (outcome = 'rejected')::int,
        statement_timestamp(), CASE WHEN outcome = 'success' THEN statement_timestamp() END, outcome, status,
        (outcome = 'temporary')::int, CASE WHEN outcome = 'temporary' THEN statement_timestamp() + federation_peer_backoff(1, retry_seconds) END)
    ON CONFLICT (authority, direction) DO UPDATE SET
        success_count = p.success_count + excluded.success_count,
        temporary_count = p.temporary_count + excluded.temporary_count,
        rejected_count = p.rejected_count + excluded.rejected_count,
        last_attempt_at = greatest(p.last_attempt_at, excluded.last_attempt_at),
        last_success_at = greatest(p.last_success_at, excluded.last_success_at),
        last_result = CASE WHEN excluded.last_attempt_at >= p.last_attempt_at THEN outcome ELSE p.last_result END,
        last_status = CASE WHEN excluded.last_attempt_at >= p.last_attempt_at THEN status ELSE p.last_status END,
        failure_streak = CASE WHEN excluded.last_attempt_at < p.last_attempt_at THEN p.failure_streak
            WHEN outcome <> 'temporary' THEN 0 WHEN p.resend_not_before > excluded.last_attempt_at THEN p.failure_streak
            ELSE least(12, p.failure_streak + 1) END,
        resend_not_before = CASE WHEN excluded.last_attempt_at < p.last_attempt_at THEN p.resend_not_before
            WHEN outcome <> 'temporary' THEN NULL WHEN p.resend_not_before > excluded.last_attempt_at
                THEN greatest(p.resend_not_before, excluded.resend_not_before)
            ELSE excluded.last_attempt_at + federation_peer_backoff(least(12, p.failure_streak + 1), retry_seconds) END
    RETURNING true
$$;

CREATE FUNCTION federation_peer_received(samples jsonb) RETURNS bigint LANGUAGE sql VOLATILE AS $$
    WITH merged AS (
        INSERT INTO federation_peer_traffic AS p (authority, direction, success_count, temporary_count, rejected_count,
            last_attempt_at, last_success_at, last_result, last_status)
        SELECT s.authority, 'receive', s.success_count, s.temporary_count, s.rejected_count,
            s.last_attempt_at, s.last_success_at, s.last_result, s.last_status
        FROM jsonb_to_recordset(samples) AS s(authority text, success_count bigint, temporary_count bigint,
            rejected_count bigint, last_attempt_at timestamptz, last_success_at timestamptz, last_result text, last_status integer)
        ORDER BY s.authority
        ON CONFLICT (authority, direction) DO UPDATE SET
            success_count = p.success_count + excluded.success_count,
            temporary_count = p.temporary_count + excluded.temporary_count,
            rejected_count = p.rejected_count + excluded.rejected_count,
            last_attempt_at = greatest(p.last_attempt_at, excluded.last_attempt_at),
            last_success_at = greatest(p.last_success_at, excluded.last_success_at),
            last_result = CASE WHEN excluded.last_attempt_at >= p.last_attempt_at THEN excluded.last_result ELSE p.last_result END,
            last_status = CASE WHEN excluded.last_attempt_at >= p.last_attempt_at THEN excluded.last_status ELSE p.last_status END
        RETURNING 1
    ) SELECT count(*) FROM merged
$$;

CREATE FUNCTION federation_peer_prune() RETURNS bigint LANGUAGE sql VOLATILE AS $$
    WITH expired AS (SELECT authority, direction FROM federation_peer_traffic
        WHERE last_attempt_at < statement_timestamp() - interval '7 days'
        ORDER BY last_attempt_at LIMIT 512 FOR UPDATE SKIP LOCKED),
    removed AS (DELETE FROM federation_peer_traffic p USING expired e
        WHERE (p.authority, p.direction) = (e.authority, e.direction) RETURNING 1)
    SELECT count(*) FROM removed
$$;

CREATE FUNCTION federation_peer_ready(uri text) RETURNS boolean LANGUAGE sql STABLE STRICT AS $$
    SELECT NOT EXISTS (SELECT FROM federation_peer_traffic
        WHERE authority = federation_peer_uri_authority(uri) AND direction = 'send'
          AND resend_not_before > statement_timestamp())
$$;

CREATE FUNCTION federation_peer_deferred_until(uri text, scheduled timestamptz) RETURNS timestamptz LANGUAGE sql STABLE STRICT AS $$
    SELECT greatest(scheduled, (SELECT resend_not_before FROM federation_peer_traffic
        WHERE authority = federation_peer_uri_authority(uri) AND direction = 'send'))
$$;

-- Bound the published backlog from a single authority. Each relay can overshoot
-- the watermark by at most its current batch, not by the entire JetStream queue.
CREATE INDEX federation_delivery_peer_published ON federation_deliveries
    (federation_peer_uri_authority(inbox_uri), dispatch_until)
    WHERE dispatch_until IS NOT NULL AND delivered_at IS NULL AND failed_at IS NULL;
CREATE FUNCTION federation_peer_publish_room(uri text) RETURNS boolean LANGUAGE sql STABLE STRICT AS $$
    SELECT NOT EXISTS (SELECT FROM federation_deliveries
        WHERE federation_peer_uri_authority(inbox_uri) = federation_peer_uri_authority(uri)
          AND delivered_at IS NULL AND failed_at IS NULL AND dispatch_until > statement_timestamp()
        OFFSET 15 LIMIT 1)
$$;
