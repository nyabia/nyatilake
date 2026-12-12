use super::broker;
use crate::models::{
    federation_peers::{valid_prefix, PeerHistory, PeerHour},
    monitoring::{ConsumerSnapshot, QueueHistory, QueueSample, QUEUE_SAMPLE_MINUTES},
};
use crate::server::{
    auth::{self, request::Admin},
    db,
};
use chrono::{DateTime, TimeDelta, Timelike, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text, Timestamptz},
};
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;
use std::time::Duration;
use tokio::time::{Instant, MissedTickBehavior};

const PEER_HISTORY_HOURS: i64 = 24;
const QUEUE_WINDOW_HOURS: i64 = 2;

diesel::table! {
    monitoring_queue_samples (slot) {
        slot -> Timestamptz,
        observed_at -> Timestamptz,
        pending -> Int8,
        retrying -> Int8,
        leased -> Int8,
        failed_last_hour -> Int8,
        outbox -> Int8,
        effects_pending -> Nullable<Int8>,
        effects_acks -> Nullable<Int8>,
        deliveries_pending -> Nullable<Int8>,
        deliveries_acks -> Nullable<Int8>,
    }
}

diesel::define_sql_function! {
    fn monitoring_sample_queues(
        effects_pending: Nullable<BigInt>, effects_acks: Nullable<BigInt>,
        deliveries_pending: Nullable<BigInt>, deliveries_acks: Nullable<BigInt>,
    ) -> Bool;
}

pub(crate) async fn collect_history() {
    let seconds = QUEUE_SAMPLE_MINUTES * 60;
    let elapsed = Utc::now().timestamp().rem_euclid(seconds);
    let mut ticks = tokio::time::interval_at(
        Instant::now() + Duration::from_secs((seconds - elapsed) as u64),
        Duration::from_secs(seconds as u64),
    );
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        if !matches!(
            tokio::time::timeout(Duration::from_secs(12), record_sample()).await,
            Ok(Ok(()))
        ) {
            tracing::warn!("queue history sample unavailable");
        }
        ticks.tick().await;
    }
}

async fn record_sample() -> Result<(), ServerFnError> {
    let (_, effects, deliveries) = broker().await;
    let (effects_pending, effects_acks) = work(effects.0);
    let (deliveries_pending, deliveries_acks) = work(deliveries.0);
    let mut conn = db::connection().await?;
    diesel::select(monitoring_sample_queues(
        effects_pending,
        effects_acks,
        deliveries_pending,
        deliveries_acks,
    ))
    .get_result::<bool>(&mut conn)
    .await
    .map_err(db::internal)?;
    Ok(())
}

fn work(consumer: Option<ConsumerSnapshot>) -> (Option<i64>, Option<i64>) {
    consumer.map_or((None, None), |c| {
        (
            i64::try_from(c.pending).ok(),
            i64::try_from(c.awaiting_ack).ok(),
        )
    })
}

pub(crate) async fn queue_history(_admin: Admin) -> Result<QueueHistory, ServerFnError> {
    use monitoring_queue_samples as s;
    let until = Utc::now();
    let from = until - TimeDelta::hours(QUEUE_WINDOW_HOURS);
    let mut conn = db::connection().await?;
    let rows = s::table
        .filter(s::slot.between(from - TimeDelta::minutes(QUEUE_SAMPLE_MINUTES), until))
        .filter(s::observed_at.between(from, until))
        .order(s::slot)
        .select((
            s::observed_at,
            s::pending,
            s::retrying,
            s::leased,
            s::failed_last_hour,
            s::outbox,
            s::effects_pending,
            s::effects_acks,
            s::deliveries_pending,
            s::deliveries_acks,
        ))
        .load::<(
            DateTime<Utc>,
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        )>(&mut conn)
        .await
        .map_err(db::internal)?;
    let samples = rows
        .into_iter()
        .map(
            |(
                observed_at,
                pending,
                retrying,
                leased,
                failed_last_hour,
                outbox,
                effects_pending,
                effects_acks,
                deliveries_pending,
                deliveries_acks,
            )| QueueSample {
                observed_at,
                pending,
                retrying,
                leased,
                failed_last_hour,
                outbox,
                effects_pending,
                effects_acks,
                deliveries_pending,
                deliveries_acks,
            },
        )
        .collect();
    Ok(QueueHistory {
        from,
        until,
        samples,
    })
}

#[derive(QueryableByName)]
struct Hour {
    #[diesel(sql_type = Timestamptz)]
    bucket: DateTime<Utc>,
    #[diesel(sql_type = Nullable<BigInt>)]
    outbound: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    outbound_errors: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    inbound: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    inbound_errors: Option<i64>,
}

pub(crate) async fn peer_history(
    _admin: Admin,
    authority: Option<&str>,
) -> Result<PeerHistory, ServerFnError> {
    if authority.is_some_and(|value| value.is_empty() || !valid_prefix(value)) {
        return Err(auth::error(400, "올바른 서버 주소를 입력하세요."));
    }
    let mut conn = db::connection().await?;
    load_peer_history(&mut conn, authority, Utc::now()).await
}

async fn load_peer_history(
    conn: &mut diesel_async::AsyncPgConnection,
    authority: Option<&str>,
    now: DateTime<Utc>,
) -> Result<PeerHistory, ServerFnError> {
    let hour = now
        - TimeDelta::seconds(i64::from(now.minute() * 60 + now.second()))
        - TimeDelta::nanoseconds(i64::from(now.nanosecond()));
    let from = hour - TimeDelta::hours(PEER_HISTORY_HOURS - 1);
    let until = hour + TimeDelta::hours(1);
    #[expect(clippy::disallowed_methods, reason = "conditional grouped aggregates with a bounded fleet/authority range; all parameters are bound")]
    let rows = diesel::sql_query(r#"
        SELECT bucket,
            sum(success_count + temporary_count + rejected_count) FILTER (WHERE direction = 'send')::bigint AS outbound,
            sum(temporary_count + rejected_count) FILTER (WHERE direction = 'send')::bigint AS outbound_errors,
            sum(success_count + temporary_count + rejected_count) FILTER (WHERE direction = 'receive')::bigint AS inbound,
            sum(temporary_count + rejected_count) FILTER (WHERE direction = 'receive')::bigint AS inbound_errors
        FROM monitoring_peer_hourly
        WHERE bucket >= $1 AND bucket < $2 AND ($3 IS NULL OR authority = $3)
        GROUP BY bucket ORDER BY bucket
    "#)
    .bind::<Timestamptz, _>(from)
    .bind::<Timestamptz, _>(until)
    .bind::<Nullable<Text>, _>(authority)
    .load::<Hour>(conn)
    .await
    .map_err(db::internal)?;
    let samples = rows
        .into_iter()
        .map(|row| PeerHour {
            bucket: row.bucket,
            outbound: row.outbound,
            outbound_errors: row.outbound_errors,
            inbound: row.inbound,
            inbound_errors: row.inbound_errors,
        })
        .collect();
    Ok(PeerHistory {
        from,
        until,
        samples,
    })
}

#[cfg(test)]
mod tests;
