BEGIN READ ONLY;
SET LOCAL statement_timeout = '5s';

WITH pending AS (
    SELECT attempt_count, last_error, leased_until,
           CASE WHEN id ~* '^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$'
                THEN uuid_extract_timestamp(id::uuid) END AS queued_at
    FROM federation_deliveries WHERE delivered_at IS NULL AND failed_at IS NULL
), federation AS (
    SELECT count(*) AS pending,
           count(*) FILTER (WHERE attempt_count > 0 AND last_error IS NOT NULL) AS retrying,
           count(*) FILTER (WHERE leased_until > now()) AS leased,
           round(extract(epoch FROM now() - min(queued_at))::numeric, 2) AS oldest_seconds,
           count(*) FILTER (WHERE queued_at IS NULL) AS unknown_age
    FROM pending
), live AS (
    SELECT count(*) AS pending,
           round(extract(epoch FROM now() - min(created_at))::numeric, 2) AS oldest_seconds
    FROM outbox WHERE delivered_at IS NULL
), terminal AS (
    SELECT count(*) AS failed,
           count(*) FILTER (WHERE last_error = 'recipient no longer permitted') AS cancelled
    FROM federation_deliveries
    WHERE (delivered_at IS NOT NULL OR failed_at IS NOT NULL)
      AND coalesce(delivered_at, failed_at) >= now() - interval '1 hour'
      AND failed_at IS NOT NULL
)
SELECT json_build_object('federation', row_to_json(federation),
    'failed_last_hour', terminal.failed, 'cancelled_last_hour', terminal.cancelled,
    'live', row_to_json(live)) FROM federation, live, terminal;
COMMIT;
