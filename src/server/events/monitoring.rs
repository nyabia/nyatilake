mod failures;
pub(crate) use failures::{failure, failures};
mod peers;
pub(crate) use peers::page as peer_page;
mod retry;
pub(crate) use retry::retry;

use super::EVENTS;
use crate::models::monitoring::{ConsumerSnapshot, QueueSnapshot};
use crate::server::{
    auth, db,
    schema::{federation_deliveries as f, outbox},
};
use async_nats::jetstream;
use chrono::{TimeDelta, Utc};
use diesel::{
    dsl::{count, count_star},
    prelude::*,
};
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;
use std::time::Duration;

async fn require_admin() -> Result<(), ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    Ok(())
}

pub async fn snapshot() -> Result<QueueSnapshot, ServerFnError> {
    require_admin().await?;
    let observed_at = Utc::now();
    let (pending, retrying, leased, failed_last_hour, cancelled_last_hour, outbox) = {
        let mut conn = db::connection().await?;
        let (pending, retrying, leased) = f::table
            .filter(f::delivered_at.is_null().and(f::failed_at.is_null()))
            .select((
                count_star(),
                count(f::last_error).aggregate_filter(f::attempt_count.gt(0)),
                count(f::leased_until)
                    .aggregate_filter(f::leased_until.gt(observed_at).assume_not_null()),
            ))
            .first::<(i64, i64, i64)>(&mut conn)
            .await
            .map_err(db::internal)?;

        let (failed, cancelled) = f::table
            .filter(f::failed_at.ge(observed_at - TimeDelta::hours(1)))
            .select((
                count_star(),
                count(f::last_error).aggregate_filter(
                    f::last_error
                        .eq("recipient no longer permitted")
                        .assume_not_null(),
                ),
            ))
            .first::<(i64, i64)>(&mut conn)
            .await
            .map_err(db::internal)?;
        let live = outbox::table
            .filter(outbox::delivered_at.is_null())
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .map_err(db::internal)?;
        (pending, retrying, leased, failed, cancelled, live)
    };

    let js = EVENTS.get().map(|events| &events.jetstream);
    let (effects, deliveries) = tokio::join!(
        consumer(js, "NYATILAKE_JOBS", "effects"),
        consumer(js, "NYATILAKE_FEDERATION", "deliveries")
    );
    Ok(QueueSnapshot {
        observed_at,
        pending,
        retrying,
        leased,
        failed_last_hour,
        cancelled_last_hour,
        outbox,
        effects: effects.0,
        deliveries: deliveries.0,
        effects_problem: effects.1,
        deliveries_problem: deliveries.1,
    })
}

/// Reports a bounded diagnostic code instead of a raw NATS error or address.
async fn consumer(
    js: Option<&jetstream::Context>,
    stream: &str,
    name: &str,
) -> (Option<ConsumerSnapshot>, Option<String>) {
    let Some(js) = js else {
        return (None, Some("runtime_unavailable".to_owned()));
    };
    let stream = match tokio::time::timeout(Duration::from_secs(3), js.get_stream(stream)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(_)) => return (None, Some("stream_unavailable".to_owned())),
        Err(_) => return (None, Some("timeout".to_owned())),
    };
    let info = match tokio::time::timeout(Duration::from_secs(3), stream.consumer_info(name)).await
    {
        Ok(Ok(info)) => info,
        Ok(Err(_)) => return (None, Some("consumer_unavailable".to_owned())),
        Err(_) => return (None, Some("timeout".to_owned())),
    };
    (
        Some(ConsumerSnapshot {
            messages: stream.cached_info().state.messages,
            pending: info.num_pending,
            awaiting_ack: info.num_ack_pending,
            waiting: info.num_waiting,
            redelivered: info.num_redelivered,
        }),
        None,
    )
}
