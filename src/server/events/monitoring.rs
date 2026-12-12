mod failures;
pub(crate) use failures::{failure, failures};
mod history;
pub(crate) use history::{collect_history, peer_history, queue_history};
mod peers;
pub(crate) use peers::page as peer_page;
mod retry;
pub(crate) use retry::retry;

use super::EVENTS;
use crate::models::monitoring::{ConsumerSnapshot, NatsConnection, QueueSnapshot};
use crate::server::{auth::request::Admin, db};
use async_nats::{connection::State, jetstream};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;
use std::time::Duration;

diesel::table! {
    monitoring_queue_now (observed_at) {
        observed_at -> Timestamptz,
        pending -> Int8,
        retrying -> Int8,
        leased -> Int8,
        failed_last_hour -> Int8,
        cancelled_last_hour -> Int8,
        outbox -> Int8,
        oldest_due_seconds -> Nullable<Int8>,
        oldest_outbox_seconds -> Nullable<Int8>,
    }
}

#[derive(Queryable)]
struct Counts {
    observed_at: DateTime<Utc>,
    pending: i64,
    retrying: i64,
    leased: i64,
    failed_last_hour: i64,
    cancelled_last_hour: i64,
    outbox: i64,
    oldest_due_seconds: Option<i64>,
    oldest_outbox_seconds: Option<i64>,
}

pub async fn snapshot(_admin: Admin) -> Result<QueueSnapshot, ServerFnError> {
    let read_counts = async {
        let mut conn = db::connection().await?;
        monitoring_queue_now::table
            .first::<Counts>(&mut conn)
            .await
            .map_err(db::internal)
    };
    let (counts, (nats, effects, deliveries)) = tokio::join!(read_counts, broker());
    let counts = counts?;
    Ok(QueueSnapshot {
        observed_at: counts.observed_at,
        pending: counts.pending,
        retrying: counts.retrying,
        leased: counts.leased,
        failed_last_hour: counts.failed_last_hour,
        cancelled_last_hour: counts.cancelled_last_hour,
        outbox: counts.outbox,
        oldest_due_seconds: counts.oldest_due_seconds,
        oldest_outbox_seconds: counts.oldest_outbox_seconds,
        nats,
        effects: effects.0,
        deliveries: deliveries.0,
        effects_problem: effects.1.map(str::to_owned),
        deliveries_problem: deliveries.1.map(str::to_owned),
    })
}

type Consumer = (Option<ConsumerSnapshot>, Option<&'static str>);

async fn broker() -> (NatsConnection, Consumer, Consumer) {
    let Some(events) = EVENTS.get() else {
        let problem = (None, Some("runtime_unavailable"));
        return (NatsConnection::Unavailable, problem.clone(), problem);
    };
    let state = match events.client.connection_state() {
        State::Connected => NatsConnection::Connected,
        State::Pending => NatsConnection::Pending,
        State::Disconnected => NatsConnection::Disconnected,
    };
    if state != NatsConnection::Connected {
        let problem = (None, Some("connection_unavailable"));
        return (state, problem.clone(), problem);
    }

    let (effects, deliveries) = tokio::join!(
        consumer(&events.jetstream, "NYATILAKE_JOBS", "effects"),
        consumer(&events.jetstream, "NYATILAKE_FEDERATION", "deliveries")
    );
    (state, effects, deliveries)
}

async fn consumer(js: &jetstream::Context, stream: &str, name: &str) -> Consumer {
    let query = async {
        let stream = js
            .get_stream(stream)
            .await
            .map_err(|_| "stream_unavailable")?;
        let info = stream
            .consumer_info(name)
            .await
            .map_err(|_| "consumer_unavailable")?;
        Ok(ConsumerSnapshot {
            messages: stream.cached_info().state.messages,
            pending: info.num_pending,
            awaiting_ack: info.num_ack_pending,
            waiting: info.num_waiting,
            redelivered: info.num_redelivered,
        })
    };
    match tokio::time::timeout(Duration::from_secs(3), query).await {
        Ok(Ok(value)) => (Some(value), None),
        Ok(Err(code)) => (None, Some(code)),
        Err(_) => (None, Some("timeout")),
    }
}
