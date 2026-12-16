//! PostgreSQL durable handoff/results with dedicated JetStream execution.
//! Tokens and execution leases recover crashes without retaining DB locks over HTTP.
use super::{
    actor, db, network,
    peer::{self, Outcome},
    signature,
};
use crate::server::schema::federation_deliveries;
use anyhow::{anyhow, Context};
use async_nats::jetstream::{self, consumer::PullConsumer};
use diesel::{
    dsl::{case_when, exists, not, now, IntervalDsl},
    prelude::*,
    sql_types::{Bool, Timestamptz},
};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::http::{header::CONTENT_TYPE, HeaderMap, Method, Uri};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use url::Url;

mod permit;
use permit::permitted;

static STARTED: AtomicBool = AtomicBool::new(false);
#[derive(Queryable, Selectable)]
#[diesel(table_name = federation_deliveries)]
struct Job {
    id: String,
    actor_id: String,
    inbox_uri: String,
    activity: Value,
    public_shared: bool,
    attempt_count: i32,
    #[diesel(column_name = dispatch_generation)]
    generation: i64,
}
/// Starts at most one dedicated JetStream delivery consumer per process.
/// PostgreSQL is the durable handoff/result store; NATS carries execution tokens.
pub fn spawn_worker() {
    if !super::super::config().federation_enabled || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(super::site_profile::worker());
    tokio::spawn(super::parent_lookup::worker());
    tokio::spawn(async {
        loop {
            if run().await.is_err() {
                tracing::warn!("federation delivery reconnecting");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

const SUBJECT: &str = "nyatilake.federation.deliver";
const STREAM: &str = "NYATILAKE_FEDERATION";
const DISPATCH_MESSAGE_BYTES: i32 = 1024;
const ACK_WAIT: Duration = Duration::from_secs(90);
const DISPATCH_BATCH: i64 = 32;
const CLEANUP_BATCH: i64 = 256;

fn err(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow!(error.to_string())
}

#[derive(Queryable, Selectable, Serialize, Deserialize)]
#[diesel(table_name = federation_deliveries)]
struct Dispatch {
    id: String,
    #[diesel(column_name = dispatch_generation)]
    generation: i64,
}

fn validate_delivery_stream(cfg: &jetstream::stream::Config) -> anyhow::Result<()> {
    // Keep token size bounded independently of total capacity on the broker.
    anyhow::ensure!(
        cfg.subjects == [SUBJECT]
            && cfg.retention == jetstream::stream::RetentionPolicy::WorkQueue
            && cfg.discard == jetstream::stream::DiscardPolicy::New
            && cfg.storage == jetstream::stream::StorageType::File
            && cfg.max_age.is_zero()
            && !cfg.no_ack
            && cfg.max_messages > 0
            && cfg.max_bytes > 0
            && (1..=DISPATCH_MESSAGE_BYTES).contains(&cfg.max_message_size),
        "federation stream policy mismatch"
    );
    Ok(())
}

fn validate_delivery_consumer(cfg: &jetstream::consumer::Config) -> anyhow::Result<()> {
    anyhow::ensure!(
        cfg.ack_policy == jetstream::consumer::AckPolicy::Explicit
            && cfg.filter_subject == SUBJECT
            && cfg.filter_subjects.is_empty()
            && cfg.max_deliver <= 0
            && cfg.ack_wait == ACK_WAIT
            && cfg.max_ack_pending > 0,
        "federation consumer policy mismatch"
    );
    Ok(())
}

async fn queue() -> anyhow::Result<(jetstream::Context, PullConsumer)> {
    let nc = async_nats::ConnectOptions::new()
        .connection_timeout(Duration::from_secs(3))
        .connect(&super::super::config().nats_url)
        .await
        .map_err(err)?;
    let js = jetstream::new(nc);

    let stream = js
        .get_or_create_stream(jetstream::stream::Config {
            name: STREAM.into(),
            subjects: vec![SUBJECT.into()],
            retention: jetstream::stream::RetentionPolicy::WorkQueue,
            discard: jetstream::stream::DiscardPolicy::New,
            storage: jetstream::stream::StorageType::File,
            max_messages: 20_000,
            max_bytes: 8 * 1024 * 1024,
            max_message_size: DISPATCH_MESSAGE_BYTES,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .map_err(err)?;
    validate_delivery_stream(&stream.cached_info().config)?;

    let consumer: PullConsumer = stream
        .get_or_create_consumer(
            "deliveries",
            jetstream::consumer::pull::Config {
                durable_name: Some("deliveries".into()),
                filter_subject: SUBJECT.into(),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ack_wait: ACK_WAIT,
                max_ack_pending: 16,
                max_deliver: -1,
                ..Default::default()
            },
        )
        .await
        .map_err(err)?;
    validate_delivery_consumer(&consumer.cached_info().config)?;
    Ok((js, consumer))
}

async fn run() -> anyhow::Result<()> {
    let (js, consumer) = queue().await?;
    let client = network::client(&super::super::config().federation_test_origins)?;
    // A relay/publish failure must not cancel another destination's HTTP work.
    let relay_task = tokio::spawn(async move {
        loop {
            if relay(&js).await.is_err() {
                tracing::warn!("federation handoff will retry");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let result = consume(&client, consumer).await;
    relay_task.abort();
    result
}

async fn relay(js: &jetstream::Context) -> anyhow::Result<()> {
    let mut next_cleanup = tokio::time::Instant::now();
    loop {
        let mut cleanup_backlog = false;
        if tokio::time::Instant::now() >= next_cleanup {
            cleanup_backlog = cleanup().await?;
            if !cleanup_backlog {
                next_cleanup = tokio::time::Instant::now() + Duration::from_secs(60);
            }
        }
        let count = dispatch_ready(js).await?;
        // Interleave full cleanup and dispatch batches so expiry stays caught up
        // without monopolizing the relay or increasing either batch size.
        if cleanup_backlog || count == DISPATCH_BATCH as usize {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

async fn dispatch_ready(js: &jetstream::Context) -> anyhow::Result<usize> {
    let mut conn = db::connection().await.map_err(err)?;
    // Autocommit releases all locks before publishing. A crash or lost publish
    // acknowledgement leaves a bounded dispatch lease, never a lost job.
    use federation_deliveries as d;

    let (ready, prior) = diesel::alias!(d as ready, d as prior);
    let eligible = ready
        .select(ready.field(d::id))
        .filter(ready.field(d::delivered_at).is_null())
        .filter(ready.field(d::failed_at).is_null())
        .filter(ready.field(d::next_attempt_at).le(now))
        .filter(
            ready
                .field(d::leased_until)
                .is_null()
                .or(ready.field(d::leased_until).lt(now)),
        )
        .filter(
            ready
                .field(d::dispatch_until)
                .is_null()
                .or(ready.field(d::dispatch_until).lt(now)),
        )
        .filter(peer::federation_peer_ready(ready.field(d::inbox_uri)))
        .filter(peer::federation_peer_publish_room(
            ready.field(d::inbox_uri),
        ))
        .filter(not(exists(
            prior
                .filter(prior.field(d::actor_id).eq(ready.field(d::actor_id)))
                .filter(prior.field(d::inbox_uri).eq(ready.field(d::inbox_uri)))
                .filter(prior.field(d::sequence).lt(ready.field(d::sequence)))
                .filter(prior.field(d::delivered_at).is_null())
                .filter(prior.field(d::failed_at).is_null())
                .select(prior.field(d::id)),
        )))
        .order(ready.field(d::sequence))
        .limit(DISPATCH_BATCH)
        .for_update()
        .skip_locked();
    let rows = diesel::update(d::table.filter(d::id.eq_any(eligible)))
        .set((
            d::dispatch_generation.eq(d::dispatch_generation + 1),
            d::dispatch_until.eq((now.into_sql::<Timestamptz>() + 120.seconds()).nullable()),
        ))
        .returning(Dispatch::as_returning())
        .load::<Dispatch>(&mut conn)
        .await?;
    drop(conn);
    let count = rows.len();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    for dispatch in rows {
        let mut headers = async_nats::HeaderMap::new();
        headers.insert(
            "Nats-Msg-Id",
            format!("{}:{}", dispatch.id, dispatch.generation),
        );
        tokio::time::timeout_at(deadline, async {
            js.publish_with_headers(SUBJECT, headers, serde_json::to_vec(&dispatch)?.into())
                .await
                .map_err(err)?
                .await
                .map_err(err)?;
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("federation publish deadline")??;
    }
    Ok(count)
}

async fn cleanup() -> anyhow::Result<bool> {
    use crate::server::schema::federation_receipts as r;
    use diesel::sql_types::Nullable;
    use federation_deliveries as d;

    diesel::define_sql_function! {
        #[sql_name = "coalesce"]
        fn terminal_at(delivered_at: Nullable<Timestamptz>, failed_at: Nullable<Timestamptz>)
            -> Nullable<diesel::sql_types::Timestamptz>;
    }

    let mut conn = db::connection().await.map_err(err)?;
    // Proposed MVP retention defaults: minimal receipts 30 days, terminal
    // delivery payloads 7 days. Domain identities/tombstones are not removed.
    let receipt = diesel::alias!(r as expired_receipt);
    let receipts = receipt
        .select(receipt.field(r::activity_uri))
        .filter(
            receipt
                .field(r::received_at)
                .lt(now.into_sql::<Timestamptz>() - 30.days()),
        )
        .order(receipt.field(r::received_at))
        .limit(CLEANUP_BATCH)
        .for_update()
        .skip_locked();
    let receipts_removed = diesel::delete(r::table.filter(r::activity_uri.eq_any(receipts)))
        .execute(&mut conn)
        .await?;

    let delivery = diesel::alias!(d as expired_delivery);
    let terminal = terminal_at(
        delivery.field(d::delivered_at),
        delivery.field(d::failed_at),
    );
    let deliveries = delivery
        .select(delivery.field(d::id))
        .filter(
            delivery
                .field(d::delivered_at)
                .is_not_null()
                .or(delivery.field(d::failed_at).is_not_null()),
        )
        .filter(terminal.lt((now.into_sql::<Timestamptz>() - 7.days()).nullable()))
        .order((terminal, delivery.field(d::id)))
        .limit(CLEANUP_BATCH)
        .for_update()
        .skip_locked();
    let deliveries_removed = diesel::delete(d::table.filter(d::id.eq_any(deliveries)))
        .execute(&mut conn)
        .await?;
    actor::expire_lookup_handles(&mut conn).await?;
    diesel::select(peer::federation_peer_prune())
        .get_result::<i64>(&mut conn)
        .await?;
    Ok(receipts_removed == CLEANUP_BATCH as usize || deliveries_removed == CLEANUP_BATCH as usize)
}

async fn consume(
    client: &reqwest_middleware::ClientWithMiddleware,
    consumer: PullConsumer,
) -> anyhow::Result<()> {
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(1)
        .messages()
        .await
        .map_err(err)?;
    let max_in_flight = crate::server::config().limits.delivery_concurrency;
    let mut tasks = tokio::task::JoinSet::new();
    let mut ended = false;

    loop {
        if ended && tasks.is_empty() {
            anyhow::bail!("federation consumer ended");
        }
        tokio::select! {
            message = messages.next(), if !ended && tasks.len() < max_in_flight => {
                if let Some(Ok(message)) = message {
                    let client = client.clone();
                    tasks.spawn(async move {
                        tokio::time::timeout(Duration::from_secs(55), process_message(&client, message))
                            .await.context("federation message deadline")?
                    });
                } else {
                    // Stop admission and drain running tasks before reconnecting.
                    ended = true;
                }
            }
            result = tasks.join_next(), if !tasks.is_empty() => {
                if !matches!(result, Some(Ok(Ok(())))) {
                    tracing::warn!("federation delivery attempt will be recovered");
                }
            }
        }
    }
}

async fn process_message(
    client: &reqwest_middleware::ClientWithMiddleware,
    message: jetstream::Message,
) -> anyhow::Result<()> {
    let dispatch: Dispatch = serde_json::from_slice(&message.payload)?;
    if let Some(job) = claim(&dispatch).await? {
        tokio::time::timeout(Duration::from_secs(45), execute(client, &job))
            .await
            .context("federation execution deadline")??;
    }
    // Commit first; a lost ACK redelivery sees durable state before any HTTP.
    message.double_ack().await.map_err(err)?;
    Ok(())
}

async fn claim(dispatch: &Dispatch) -> anyhow::Result<Option<Job>> {
    use federation_deliveries as d;

    let mut conn = db::connection().await.map_err(err)?;
    // Imported rows can retain a non-canonical URL spelling (e.g. Unicode or IPv6).
    // Never trust a peer label from the broker or spend an attempt on a spelling alias.
    let stored = d::table
        .find(&dispatch.id)
        .filter(d::dispatch_generation.eq(dispatch.generation))
        .select(d::inbox_uri)
        .first::<String>(&mut conn)
        .await
        .optional()?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let parsed = Url::parse(&stored).ok();
    let normalized = parsed.as_ref().map(Url::as_str).unwrap_or(stored.as_str());
    // Generation fences expired publish attempts; execution lease and the
    // predecessor predicate also guard duplicate consumers and per-inbox order.
    let prior = diesel::alias!(d as claim_prior);
    let job = diesel::update(
        d::table
            .filter(d::id.eq(&dispatch.id))
            .filter(d::dispatch_generation.eq(dispatch.generation))
            .filter(d::inbox_uri.eq(&stored))
            .filter(d::delivered_at.is_null())
            .filter(d::failed_at.is_null())
            .filter(d::next_attempt_at.le(now))
            .filter(d::leased_until.is_null().or(d::leased_until.lt(now)))
            .filter(peer::federation_peer_ready(normalized))
            .filter(not(exists(
                prior
                    .filter(prior.field(d::actor_id).eq(d::actor_id))
                    .filter(prior.field(d::inbox_uri).eq(d::inbox_uri))
                    .filter(prior.field(d::sequence).lt(d::sequence))
                    .filter(prior.field(d::delivered_at).is_null())
                    .filter(prior.field(d::failed_at).is_null())
                    .select(prior.field(d::id)),
            ))),
    )
    .set((
        d::leased_until.eq((now.into_sql::<Timestamptz>() + 60.seconds()).nullable()),
        d::attempt_count.eq(d::attempt_count + 1),
    ))
    .returning(Job::as_returning())
    .get_result::<Job>(&mut conn)
    .await
    .optional()?;
    if job.is_none() {
        // A token may already be in JetStream when another job starts the cooldown.
        // Return the publish lease without incrementing attempts or waiting out 120s.
        diesel::update(
            d::table
                .filter(d::id.eq(&dispatch.id))
                .filter(d::dispatch_generation.eq(dispatch.generation))
                .filter(d::dispatch_until.is_not_null())
                .filter(d::leased_until.is_null().or(d::leased_until.lt(now)))
                .filter(d::delivered_at.is_null())
                .filter(d::failed_at.is_null()),
        )
        .set((
            d::dispatch_until.eq(None::<chrono::DateTime<chrono::Utc>>),
            d::next_attempt_at.eq(case_when(
                (stored != normalized).into_sql::<Bool>(),
                peer::federation_peer_deferred_until(normalized, d::next_attempt_at),
            )
            .otherwise(d::next_attempt_at)),
        ))
        .execute(&mut conn)
        .await?;
    }
    Ok(job)
}

async fn execute(
    client: &reqwest_middleware::ClientWithMiddleware,
    job: &Job,
) -> anyhow::Result<()> {
    if !permitted(job).await? {
        return finish_cancelled(job).await;
    }
    let result = deliver(client, job).await.unwrap_or(Attempt {
        peer: None,
        outcome: Outcome::Temporary,
        status: None,
        retry_seconds: 0,
    });
    let success = result.outcome == Outcome::Success;
    // Do not follow redirects; retain the existing per-job retry budget for non-4xx replies.
    let retry_job =
        result.outcome == Outcome::Temporary || result.status.is_some_and(|s| !s.is_client_error());
    let final_failure = !success && (!retry_job || job.attempt_count >= 16);
    let error = (!success).then(|| {
        result
            .status
            .map(|s| format!("HTTP {}", s.as_u16()))
            .unwrap_or_else(|| "delivery unavailable".to_owned())
    });
    let delay = (1_i64 << job.attempt_count.clamp(1, 11)).max(i64::from(result.retry_seconds));
    use federation_deliveries as d;
    let mut conn = db::connection().await.map_err(err)?;
    (*conn)
        .transaction::<_, anyhow::Error, _>(async |conn| {
            let changed = diesel::update(
                d::table
                    .filter(d::id.eq(&job.id))
                    .filter(d::attempt_count.eq(job.attempt_count))
                    .filter(d::dispatch_generation.eq(job.generation))
                    .filter(d::delivered_at.is_null())
                    .filter(d::failed_at.is_null()),
            )
            .set((
                d::delivered_at.eq(case_when(
                    success.into_sql::<Bool>(),
                    now.into_sql::<Timestamptz>(),
                )),
                d::failed_at.eq(case_when(
                    final_failure.into_sql::<Bool>(),
                    now.into_sql::<Timestamptz>(),
                )),
                d::leased_until.eq(None::<chrono::DateTime<chrono::Utc>>),
                d::dispatch_until.eq(None::<chrono::DateTime<chrono::Utc>>),
                d::next_attempt_at.eq(case_when(
                    (success || final_failure).into_sql::<Bool>(),
                    d::next_attempt_at,
                )
                .otherwise(now.into_sql::<Timestamptz>() + delay.seconds())),
                d::last_error.eq(error.as_deref()),
            ))
            .execute(conn)
            .await?;
            if changed == 1 {
                if let Some(peer) = &result.peer {
                    peer::sent(
                        conn,
                        peer,
                        result.outcome,
                        result.status,
                        result.retry_seconds,
                    )
                    .await?;
                }
            }
            Ok(())
        })
        .await
}

struct Attempt {
    peer: Option<peer::Authority>,
    outcome: Outcome,
    status: Option<reqwest::StatusCode>,
    retry_seconds: i32,
}

fn retry_after(
    value: Option<&reqwest::header::HeaderValue>,
    received_at: chrono::DateTime<chrono::Utc>,
) -> i32 {
    let Some(s) = value.and_then(|v| v.to_str().ok()).map(str::trim) else {
        return 0;
    };
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
        return s.parse::<u64>().unwrap_or(u64::MAX).min(3600) as i32;
    }
    chrono::DateTime::parse_from_rfc2822(s)
        .map(|d| (d.to_utc() - received_at).num_seconds().clamp(0, 3600) as i32)
        .unwrap_or(0)
}

async fn deliver(
    client: &reqwest_middleware::ClientWithMiddleware,
    job: &Job,
) -> anyhow::Result<Attempt> {
    let key = actor::local_signing_key(&job.actor_id).await?;
    let inbox: Url = job.inbox_uri.parse()?;
    let authority = peer::Authority::from_url(&inbox).context("invalid destination authority")?;
    anyhow::ensure!(
        Some(&authority) != peer::Authority::from_url(&Url::parse(&super::origin())?).as_ref(),
        "destination is local"
    );
    let uri: Uri = inbox.as_str().parse()?;
    let bytes = serde_json::to_vec(&job.activity)?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, "application/activity+json".parse()?);
    signature::sign(
        &Method::POST,
        &uri,
        &mut headers,
        &bytes,
        &key.id,
        &key.private_pem,
    )?;
    let response = client.post(inbox).headers(headers).body(bytes).send().await;
    match response {
        Ok(response) => {
            let status = response.status();
            let outcome = Outcome::from_status(status);
            let retry_seconds = if outcome == Outcome::Temporary {
                retry_after(
                    response.headers().get(reqwest::header::RETRY_AFTER),
                    chrono::Utc::now(),
                )
            } else {
                0
            };
            Ok(Attempt {
                peer: Some(authority),
                outcome,
                status: Some(status),
                retry_seconds,
            })
        }
        Err(e) if super::fetch::destination_denied(&e) => Ok(Attempt {
            peer: None,
            outcome: Outcome::Rejected,
            status: None,
            retry_seconds: 0,
        }),
        Err(reqwest_middleware::Error::Reqwest(e)) if !e.is_builder() => Ok(Attempt {
            peer: Some(authority),
            outcome: Outcome::Temporary,
            status: None,
            retry_seconds: 0,
        }),
        Err(_) => anyhow::bail!("delivery preparation unavailable"),
    }
}

async fn finish_cancelled(job: &Job) -> anyhow::Result<()> {
    let mut conn = db::connection().await.map_err(|e| anyhow!(e.to_string()))?;
    diesel::update(
        federation_deliveries::table
            .filter(federation_deliveries::id.eq(&job.id))
            .filter(federation_deliveries::attempt_count.eq(job.attempt_count))
            .filter(federation_deliveries::dispatch_generation.eq(job.generation)),
    )
    .set((
        federation_deliveries::failed_at.eq(diesel::dsl::now),
        federation_deliveries::leased_until.eq(None::<chrono::DateTime<chrono::Utc>>),
        federation_deliveries::dispatch_until.eq(None::<chrono::DateTime<chrono::Utc>>),
        federation_deliveries::last_error.eq(Some("recipient no longer permitted")),
    ))
    .execute(&mut conn)
    .await?;
    Ok(())
}

#[cfg(test)]
#[path = "../delivery_tests.rs"]
mod tests;
