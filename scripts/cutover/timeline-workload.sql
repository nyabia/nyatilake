-- psql -X -d "$SOURCE_DATABASE_URL" -v end_date="$END_DATE" -f scripts/cutover/timeline-workload.sql
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'UTC';

SELECT (:'end_date'::date - 30)::timestamp AT TIME ZONE 'Asia/Seoul' AS hour_start,
       :'end_date'::date::timestamp AT TIME ZONE 'Asia/Seoul' AS hour_end,
       (:'end_date'::date - 30)::timestamp AT TIME ZONE 'UTC' AS day_start,
       :'end_date'::date::timestamp AT TIME ZONE 'UTC' AS day_end
\gset

SELECT :'hour_start'::timestamptz AS hourly_from_utc, :'hour_end'::timestamptz AS hourly_until_utc,
       :'day_start'::timestamptz AS daily_from_utc, :'day_end'::timestamptz AS daily_until_utc;

WITH hours AS (
    SELECT extract(epoch FROM at_hour)::bigint AS bucket
    FROM generate_series(:'hour_start'::timestamptz, :'hour_end'::timestamptz - interval '1 hour',
                         interval '1 hour') AS at_hour
)
SELECT metric, count(value) AS observed_hours, count(*) - count(value) AS missing_hours,
       count(*) FILTER (WHERE value = 0) AS zero_hours, sum(value) AS total,
       percentile_disc(0.95) WITHIN GROUP (ORDER BY value) AS p95_per_hour, max(value) AS max_per_hour
FROM hours h
LEFT JOIN mk.__chart__notes n ON n.date = h.bucket
LEFT JOIN mk.__chart__ap_request a ON a.date = h.bucket
LEFT JOIN mk.__chart__network w ON w.date = h.bucket
CROSS JOIN LATERAL (VALUES
    ('local_created', n.___local_inc), ('local_deleted', n.___local_dec),
    ('remote_created', n.___remote_inc), ('remote_deleted', n.___remote_dec),
    ('ap_inbox_received', a."___inboxReceived"), ('ap_delivery_succeeded', a."___deliverSucceeded"),
    ('ap_delivery_failed', a."___deliverFailed"),
    ('ap_delivery_attempts', a."___deliverSucceeded"::bigint + a."___deliverFailed"),
    ('network_incoming_requests', w."___incomingRequests")
) AS metrics(metric, value)
GROUP BY metric ORDER BY metric;

WITH users_per_bucket AS (
    SELECT 'hour' AS period, a.___read AS readers, a.___write AS writers
    FROM generate_series(:'hour_start'::timestamptz, :'hour_end'::timestamptz - interval '1 hour',
                         interval '1 hour') AS at_hour
    LEFT JOIN mk.__chart__active_users a ON a.date = extract(epoch FROM at_hour)::bigint
    UNION ALL
    SELECT 'UTC day', a.___read, a.___write
    FROM generate_series(:'day_start'::timestamptz, :'day_end'::timestamptz - interval '1 day',
                         interval '1 day') AS at_day
    LEFT JOIN mk.__chart_day__active_users a ON a.date = extract(epoch FROM at_day)::bigint
)
SELECT period, metric, count(value) AS observed, count(*) - count(value) AS missing,
       count(*) FILTER (WHERE value = 0) AS zero, count(*) FILTER (WHERE value > 0) AS positive,
       percentile_disc(0.5) WITHIN GROUP (ORDER BY value) AS p50_users,
       percentile_disc(0.95) WITHIN GROUP (ORDER BY value) AS p95_users, max(value) AS max_users
FROM users_per_bucket
CROSS JOIN LATERAL (VALUES ('readers', readers), ('writers', writers)) AS metrics(metric, value)
GROUP BY period, metric ORDER BY period, metric;

SELECT "enableFanoutTimeline", "enableFanoutTimelineDbFallback", "perUserHomeTimelineCacheMax",
       "perLocalUserUserTimelineCacheMax", "perRemoteUserUserTimelineCacheMax", "perUserListTimelineCacheMax"
FROM mk.meta;

WITH local_following AS (
    SELECT u."isBot" AS bot, count(f."followeeId") AS followees
    FROM mk."user" u LEFT JOIN mk.following f ON f."followerId" = u.id
    WHERE u.host IS NULL GROUP BY u.id, u."isBot"
)
SELECT bot, count(*) AS local_accounts, count(*) FILTER (WHERE followees = 0) AS following_none,
       percentile_disc(0.5) WITHIN GROUP (ORDER BY followees) AS p50_followees, max(followees) AS max_followees
FROM local_following GROUP BY bot ORDER BY bot;

ROLLBACK;
