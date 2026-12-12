CREATE VIEW monitoring_queue_now AS
WITH delivery AS (
    SELECT count(*) AS pending,
           count(*) FILTER (WHERE attempt_count > 0 AND last_error IS NOT NULL) AS retrying,
           count(*) FILTER (WHERE leased_until > statement_timestamp()) AS leased,
           min(next_attempt_at) FILTER (WHERE next_attempt_at <= statement_timestamp()) AS oldest_due
    FROM federation_deliveries WHERE delivered_at IS NULL AND failed_at IS NULL
), terminal AS (
    SELECT count(*) AS failed_last_hour,
           count(*) FILTER (WHERE last_error = 'recipient no longer permitted') AS cancelled_last_hour
    FROM federation_deliveries
    WHERE (delivered_at IS NOT NULL OR failed_at IS NOT NULL)
      AND coalesce(delivered_at, failed_at) >= statement_timestamp() - interval '1 hour'
      AND failed_at IS NOT NULL
), live AS (
    SELECT count(*) AS outbox, min(created_at) AS oldest_outbox
    FROM outbox WHERE delivered_at IS NULL
)
SELECT statement_timestamp() AS observed_at, pending, retrying, leased,
       failed_last_hour - cancelled_last_hour AS failed_last_hour, cancelled_last_hour, outbox,
       extract(epoch FROM statement_timestamp() - oldest_due)::bigint AS oldest_due_seconds,
       extract(epoch FROM statement_timestamp() - oldest_outbox)::bigint AS oldest_outbox_seconds
FROM delivery, terminal, live;

CREATE TABLE monitoring_queue_samples (
    slot timestamptz PRIMARY KEY,
    observed_at timestamptz NOT NULL,
    pending bigint NOT NULL,
    retrying bigint NOT NULL,
    leased bigint NOT NULL,
    failed_last_hour bigint NOT NULL,
    outbox bigint NOT NULL,
    effects_pending bigint,
    effects_acks bigint,
    deliveries_pending bigint,
    deliveries_acks bigint
);

CREATE TABLE monitoring_peer_hourly (
    authority text NOT NULL,
    bucket timestamptz NOT NULL,
    direction text NOT NULL,
    success_count bigint NOT NULL,
    temporary_count bigint NOT NULL,
    rejected_count bigint NOT NULL,
    PRIMARY KEY (authority, bucket, direction)
);
CREATE INDEX monitoring_peer_hourly_expiry ON monitoring_peer_hourly (bucket);

-- Extend the existing observations, not the HTTP request/validation paths.
-- Count only new increments; pruning a cumulative row creates no traffic.
CREATE FUNCTION monitoring_capture_peer_traffic() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    accepted bigint := NEW.success_count;
    temporary bigint := NEW.temporary_count;
    rejected bigint := NEW.rejected_count;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        accepted := accepted - OLD.success_count;
        temporary := temporary - OLD.temporary_count;
        rejected := rejected - OLD.rejected_count;
    END IF;
    IF accepted + temporary + rejected > 0 THEN
        INSERT INTO monitoring_peer_hourly AS p (authority, bucket, direction, success_count, temporary_count, rejected_count)
        VALUES (NEW.authority, date_trunc('hour', statement_timestamp(), 'UTC'), NEW.direction, accepted, temporary, rejected)
        ON CONFLICT (authority, bucket, direction) DO UPDATE SET
            success_count = p.success_count + excluded.success_count,
            temporary_count = p.temporary_count + excluded.temporary_count,
            rejected_count = p.rejected_count + excluded.rejected_count;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER monitoring_peer_observation AFTER INSERT OR UPDATE OF success_count, temporary_count, rejected_count
    ON federation_peer_traffic FOR EACH ROW EXECUTE FUNCTION monitoring_capture_peer_traffic();

CREATE FUNCTION monitoring_sample_queues(effects_pending bigint, effects_acks bigint,
    deliveries_pending bigint, deliveries_acks bigint) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    sample_slot timestamptz := date_bin(interval '2 minutes', statement_timestamp(), 'epoch'::timestamptz);
BEGIN
    IF NOT pg_try_advisory_xact_lock(hashtextextended('nyatilake.monitoring.queue', 0)) THEN RETURN false; END IF;
    IF EXISTS (SELECT FROM monitoring_queue_samples WHERE slot = sample_slot) THEN RETURN false; END IF;
    INSERT INTO monitoring_queue_samples
    SELECT sample_slot, q.observed_at, q.pending, q.retrying, q.leased, q.failed_last_hour, q.outbox,
        effects_pending, effects_acks, deliveries_pending, deliveries_acks
    FROM monitoring_queue_now q;
    DELETE FROM monitoring_queue_samples WHERE slot < sample_slot - interval '24 hours';
    WITH expired AS (
        SELECT authority, bucket, direction FROM monitoring_peer_hourly
        WHERE bucket < sample_slot - interval '48 hours' ORDER BY bucket LIMIT 2048
    ) DELETE FROM monitoring_peer_hourly p USING expired e
      WHERE (p.authority, p.bucket, p.direction) = (e.authority, e.bucket, e.direction);
    RETURN true;
END
$$;
