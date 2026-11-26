//! PostgreSQL durable handoff/results with dedicated JetStream execution.
//! Tokens and execution leases recover crashes without retaining DB locks over HTTP.
use super::{actor, db, network, signature};
use crate::server::schema::federation_deliveries;
use anyhow::{anyhow, Context};
use async_nats::jetstream::{self, consumer::PullConsumer};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Int4, Jsonb, Text},
};
use diesel_async::RunQueryDsl;
use dioxus::server::axum::http::{header::CONTENT_TYPE, HeaderMap, Method, Uri};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use url::Url;

static STARTED: AtomicBool = AtomicBool::new(false);
#[derive(QueryableByName)]
struct Job {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    actor_id: String,
    #[diesel(sql_type=Text)]
    inbox_uri: String,
    #[diesel(sql_type=Jsonb)]
    activity: Value,
    #[diesel(sql_type=diesel::sql_types::Bool)]
    public_shared: bool,
    #[diesel(sql_type=Int4)]
    attempt_count: i32,
    #[diesel(sql_type=BigInt)]
    generation: i64,
}
/// Starts at most one dedicated JetStream delivery consumer per process.
/// PostgreSQL is the durable handoff/result store; NATS carries execution tokens.
pub fn spawn_worker() {
    if !super::super::config().federation_enabled || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(super::site_profile::worker());
    tokio::spawn(async {
        loop {
            if let Err(error) = run().await {
                tracing::warn!(%error, "federation delivery reconnecting");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

const SUBJECT: &str = "nyatilake.federation.deliver";
const STREAM: &str = "NYATILAKE_FEDERATION";
// MVP per-process HTTP execution budget; PG still serializes each actor/inbox.
const MAX_IN_FLIGHT: usize = 4;

fn err(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow!(error.to_string())
}

#[derive(QueryableByName, Serialize, Deserialize)]
struct Dispatch {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=BigInt)]
    generation: i64,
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
            max_message_size: 1024,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .map_err(err)?;
    let cfg = &stream.cached_info().config;
    anyhow::ensure!(
        cfg.subjects == [SUBJECT]
            && cfg.retention == jetstream::stream::RetentionPolicy::WorkQueue
            && cfg.discard == jetstream::stream::DiscardPolicy::New
            && cfg.storage == jetstream::stream::StorageType::File
            && cfg.max_age.is_zero()
            && !cfg.no_ack
            && (1..=20_000).contains(&cfg.max_messages)
            && (1..=8 * 1024 * 1024).contains(&cfg.max_bytes)
            && (1..=1024).contains(&cfg.max_message_size),
        "federation stream policy mismatch"
    );

    let consumer: PullConsumer = stream
        .get_or_create_consumer(
            "deliveries",
            jetstream::consumer::pull::Config {
                durable_name: Some("deliveries".into()),
                filter_subject: SUBJECT.into(),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ack_wait: Duration::from_secs(90),
                max_ack_pending: 16,
                max_deliver: -1,
                ..Default::default()
            },
        )
        .await
        .map_err(err)?;
    let cfg = &consumer.cached_info().config;
    anyhow::ensure!(
        cfg.ack_policy == jetstream::consumer::AckPolicy::Explicit
            && cfg.filter_subject == SUBJECT
            && cfg.max_deliver <= 0
            && cfg.ack_wait == Duration::from_secs(90)
            && (1..=16).contains(&cfg.max_ack_pending),
        "federation consumer policy mismatch"
    );
    Ok((js, consumer))
}

async fn run() -> anyhow::Result<()> {
    let (js, consumer) = queue().await?;
    let client = network::client(&super::super::config().federation_test_origins)?;
    // A relay/publish failure must not cancel another destination's HTTP work.
    let relay_task = tokio::spawn(async move {
        loop {
            if let Err(error) = relay(&js).await {
                tracing::warn!(%error, "federation handoff will retry");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let result = consume(&client, consumer).await;
    relay_task.abort();
    result
}

async fn relay(js: &jetstream::Context) -> anyhow::Result<()> {
    let mut cleaned = None::<tokio::time::Instant>;
    loop {
        if cleaned.is_none_or(|last| last.elapsed() >= Duration::from_secs(60)) {
            cleanup().await?;
            cleaned = Some(tokio::time::Instant::now());
        }
        let count = dispatch_ready(js).await?;
        if count < 32 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

async fn dispatch_ready(js: &jetstream::Context) -> anyhow::Result<usize> {
    let mut conn = db::connection().await.map_err(err)?;
    // Autocommit releases all locks before publishing. A crash or lost publish
    // acknowledgement leaves a bounded dispatch lease, never a lost job.
    let rows = diesel::sql_query("UPDATE federation_deliveries SET dispatch_generation=dispatch_generation+1,dispatch_until=now()+interval '120 seconds' WHERE id IN (SELECT d.id FROM federation_deliveries d WHERE d.delivered_at IS NULL AND d.failed_at IS NULL AND d.next_attempt_at<=now() AND (d.leased_until IS NULL OR d.leased_until<now()) AND (d.dispatch_until IS NULL OR d.dispatch_until<now()) AND NOT EXISTS(SELECT 1 FROM federation_deliveries p WHERE p.actor_id=d.actor_id AND p.inbox_uri=d.inbox_uri AND p.sequence<d.sequence AND p.delivered_at IS NULL AND p.failed_at IS NULL) ORDER BY d.sequence FOR UPDATE SKIP LOCKED LIMIT 32) RETURNING id,dispatch_generation AS generation")
            .load::<Dispatch>(&mut conn).await?;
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

async fn cleanup() -> anyhow::Result<()> {
    let mut conn = db::connection().await.map_err(err)?;
    // Proposed MVP retention defaults: minimal receipts 30 days, terminal
    // delivery payloads 7 days. Domain identities/tombstones are not removed.
    diesel::sql_query("DELETE FROM federation_receipts WHERE activity_uri IN (SELECT activity_uri FROM federation_receipts WHERE received_at<now()-interval '30 days' ORDER BY received_at LIMIT 256 FOR UPDATE SKIP LOCKED)")
        .execute(&mut conn).await?;
    diesel::sql_query("DELETE FROM federation_deliveries WHERE id IN (SELECT id FROM federation_deliveries WHERE (delivered_at IS NOT NULL OR failed_at IS NOT NULL) AND COALESCE(delivered_at,failed_at)<now()-interval '7 days' ORDER BY COALESCE(delivered_at,failed_at),id LIMIT 256 FOR UPDATE SKIP LOCKED)")
        .execute(&mut conn).await?;
    Ok(())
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
    let mut tasks = tokio::task::JoinSet::new();
    let mut ended = false;

    loop {
        if ended && tasks.is_empty() {
            anyhow::bail!("federation consumer ended");
        }
        tokio::select! {
            message = messages.next(), if !ended && tasks.len() < MAX_IN_FLIGHT => {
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
    let mut conn = db::connection().await.map_err(err)?;
    // Generation fences expired publish attempts; execution lease and the
    // predecessor predicate also guard duplicate consumers and per-inbox order.
    let job = diesel::sql_query("UPDATE federation_deliveries d SET leased_until=now()+interval '60 seconds',attempt_count=attempt_count+1 WHERE id=$1 AND dispatch_generation=$2 AND delivered_at IS NULL AND failed_at IS NULL AND next_attempt_at<=now() AND (leased_until IS NULL OR leased_until<now()) AND NOT EXISTS(SELECT 1 FROM federation_deliveries p WHERE p.actor_id=d.actor_id AND p.inbox_uri=d.inbox_uri AND p.sequence<d.sequence AND p.delivered_at IS NULL AND p.failed_at IS NULL) RETURNING id,actor_id,inbox_uri,activity,public_shared,attempt_count,dispatch_generation AS generation")
            .bind::<Text,_>(&dispatch.id).bind::<BigInt,_>(dispatch.generation)
            .get_result::<Job>(&mut conn).await.optional()?;
    drop(conn);
    Ok(job)
}

async fn execute(
    client: &reqwest_middleware::ClientWithMiddleware,
    job: &Job,
) -> anyhow::Result<()> {
    if !permitted(job).await? {
        return finish_cancelled(job).await;
    }
    let result = deliver(client, job).await;
    let mut conn = db::connection().await.map_err(err)?;
    match result {
        Ok(status) if status.is_success() => {
            diesel::update(
                federation_deliveries::table
                    .filter(federation_deliveries::id.eq(&job.id))
                    .filter(federation_deliveries::attempt_count.eq(job.attempt_count))
                    .filter(
                        federation_deliveries::dispatch_generation.eq(job.generation),
                    ),
            )
            .set((
                federation_deliveries::delivered_at.eq(diesel::dsl::now),
                federation_deliveries::leased_until
                    .eq(None::<chrono::DateTime<chrono::Utc>>),
                federation_deliveries::dispatch_until
                    .eq(None::<chrono::DateTime<chrono::Utc>>),
                federation_deliveries::last_error.eq(None::<String>),
            ))
            .execute(&mut conn)
            .await?;
        }
        Ok(status) if status.is_client_error() && !matches!(status.as_u16(), 408 | 429) => {
            diesel::update(
                federation_deliveries::table
                    .filter(federation_deliveries::id.eq(&job.id))
                    .filter(federation_deliveries::attempt_count.eq(job.attempt_count))
                    .filter(
                        federation_deliveries::dispatch_generation.eq(job.generation),
                    ),
            )
            .set((
                federation_deliveries::failed_at.eq(diesel::dsl::now),
                federation_deliveries::leased_until
                    .eq(None::<chrono::DateTime<chrono::Utc>>),
                federation_deliveries::dispatch_until
                    .eq(None::<chrono::DateTime<chrono::Utc>>),
                federation_deliveries::last_error
                    .eq(Some(format!("HTTP {}", status.as_u16()))),
            ))
            .execute(&mut conn)
            .await?;
        }
        other => {
            let terminal = job.attempt_count >= 16;
            let delay = 2_i64.pow(job.attempt_count.clamp(1, 11) as u32).min(3600);
            let error = match other {
                Ok(status) => format!("HTTP {}", status.as_u16()),
                Err(_) => "delivery unavailable".to_owned(),
            };
            // failed_at is the durable dead-letter state; it releases successors.
            diesel::sql_query("UPDATE federation_deliveries SET failed_at=CASE WHEN $4 THEN now() ELSE NULL END,leased_until=NULL,dispatch_until=NULL,next_attempt_at=now()+($5 * interval '1 second'),last_error=$6 WHERE id=$1 AND attempt_count=$2 AND dispatch_generation=$3")
                .bind::<Text,_>(&job.id).bind::<Int4,_>(job.attempt_count).bind::<BigInt,_>(job.generation)
                .bind::<diesel::sql_types::Bool,_>(terminal).bind::<BigInt,_>(delay).bind::<Text,_>(error).execute(&mut conn).await?;
        }
    }
    Ok(())
}
async fn deliver(
    client: &reqwest_middleware::ClientWithMiddleware,
    job: &Job,
) -> anyhow::Result<reqwest::StatusCode> {
    let key = actor::local_signing_key(&job.actor_id).await?;
    let inbox: Url = job.inbox_uri.parse()?;
    let uri: Uri = inbox.as_str().parse()?;
    let mut activity = job.activity.clone();
    super::private_media::address(&mut activity, &job.actor_id, &job.inbox_uri).await?;
    let bytes = serde_json::to_vec(&activity)?;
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
    Ok(client
        .post(inbox)
        .headers(headers)
        .body(bytes)
        .send()
        .await?
        .status())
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
async fn permitted(job: &Job) -> anyhow::Result<bool> {
    #[derive(QueryableByName)]
    struct Answer {
        #[diesel(sql_type=diesel::sql_types::Bool)]
        allowed: bool,
    }
    let kind = job
        .activity
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut conn = db::connection().await.map_err(|e| anyhow!(e.to_string()))?;
    if !super::policy::allowed(&mut conn, &job.inbox_uri.parse()?, true).await? {
        return Ok(false);
    }
    let delegated = diesel::sql_query("SELECT NOT EXISTS(SELECT FROM federation_actors f JOIN accounts a ON a.id=f.account_id WHERE f.inbox_uri=$1 AND NOT federation_contact_allowed(a.host,true)) AS allowed")
        .bind::<Text,_>(&job.inbox_uri).get_result::<Answer>(&mut conn).await?;
    if !delegated.allowed {
        return Ok(false);
    }

    if matches!(kind, "Delete" | "Undo") {
        return Ok(true);
    }
    let base="EXISTS(SELECT 1 FROM accounts sender WHERE sender.id=$1 AND sender.host IS NULL AND NOT sender.is_suspended) AND EXISTS(SELECT 1 FROM federation_actors remote JOIN accounts a ON a.id=remote.account_id WHERE remote.inbox_uri=$2 AND NOT a.is_suspended AND NOT EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=$1 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$1)))";
    if let Some(original) = job
        .activity
        .pointer("/object/quote")
        .and_then(Value::as_str)
    {
        let Some(id) = super::identity::resolve_note(&mut conn, original).await? else {
            return Ok(false);
        };
        if !super::quotes::target(&mut conn, &id, &job.actor_id)
            .await?
            .is_some_and(|source| source.permits(&job.actor_id))
        {
            return Ok(false);
        }
    }

    if job.public_shared {
        if kind != "Create" || job.activity["object"]["type"] != "Note" {
            return Ok(false);
        }
        let uri = job.activity["object"]["id"]
            .as_str()
            .context("missing public note")?;
        let Some(note) = super::identity::resolve_note(&mut conn, uri).await? else {
            return Ok(false);
        };
        return Ok(
            diesel::sql_query(include_str!("public_follower_delivery.sql"))
                .bind::<Text, _>(&job.actor_id)
                .bind::<Text, _>(&job.inbox_uri)
                .bind::<Text, _>(note)
                .get_result::<Answer>(&mut conn)
                .await?
                .allowed,
        );
    }

    if kind == "Update" && job.activity["object"]["type"] == "Person" {
        let query=format!("SELECT ({base}) AND EXISTS(
            SELECT FROM follows f JOIN federation_actors peer ON peer.account_id=f.follower_id
            JOIN accounts a ON a.id=f.follower_id
            WHERE f.followee_id=$1 AND peer.inbox_uri=$2 AND NOT a.is_suspended AND federation_contact_allowed(a.host,true)
              AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$1),($1,a.id)))) AS allowed");
        return Ok(diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .get_result::<Answer>(&mut conn)
            .await?
            .allowed);
    }

    if kind == "Announce" {
        let uri = job.activity["id"].as_str().context("missing Announce id")?;
        let id = super::identity::path_id(uri, &super::origin(), "/ap/activities/announce/")
            .context("invalid local Announce URI")?;
        let to_public = super::receive::addressed(&job.activity, "to")
            .is_ok_and(|to| to.iter().any(|v| v == "https://www.w3.org/ns/activitystreams#Public"));
        let query=format!("SELECT ({base}) AND EXISTS(
            SELECT FROM notes share JOIN notes target ON target.id=share.renote_of JOIN accounts author ON author.id=target.author_id
            WHERE share.id=$3 AND share.author_id=$1 AND share.pure_renote AND share.deleted_at IS NULL AND target.deleted_at IS NULL
              AND (target.visibility='public' OR (target.visibility='home' AND NOT $4)) AND NOT author.is_suspended AND NOT federation_has_rule(author.host,'blocked')
              AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN (($1,author.id),(author.id,$1)))
              AND EXISTS(SELECT FROM federation_object_recipients WHERE note_id=share.id AND inbox_uri=$2)
              AND NOT EXISTS(SELECT FROM federation_object_recipients r JOIN accounts peer ON peer.id=r.account_id WHERE r.note_id=share.id AND r.inbox_uri=$2
                AND (peer.is_suspended OR NOT federation_contact_allowed(peer.host,true)
                    OR EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((peer.id,$1),($1,peer.id),(peer.id,author.id),(author.id,peer.id)))
                    OR (peer.id<>author.id AND NOT EXISTS(SELECT FROM follows WHERE follower_id=peer.id AND followee_id=$1))))) AS allowed");
        return Ok(diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(id)
            .bind::<diesel::sql_types::Bool, _>(to_public)
            .get_result::<Answer>(&mut conn)
            .await?
            .allowed);
    }

    if kind == "Create"
        && job.activity["object"]["id"].as_str().is_some_and(|uri| {
            super::identity::path_id(uri, &super::origin(), "/ap/ballots/").is_some()
        })
    {
        let ballot = super::identity::path_id(
            job.activity["object"]["id"].as_str().unwrap_or_default(),
            &super::origin(),
            "/ap/ballots/",
        )
        .context("invalid ballot")?;

        let target=diesel::sql_query("SELECT n.id FROM note_poll_votes b JOIN notes n ON n.id=b.note_id JOIN federation_actors owner ON owner.account_id=n.author_id JOIN accounts a ON a.id=owner.account_id WHERE b.source_id=$1 AND b.account_id=$2 AND owner.inbox_uri=$3 AND owner.actor_uri=$4 AND federation_contact_allowed(a.host,true)")
            .bind::<Text,_>(ballot).bind::<Text,_>(&job.actor_id).bind::<Text,_>(&job.inbox_uri).bind::<Text,_>(job.activity["object"]["to"][0].as_str().unwrap_or_default()).get_result::<super::identity::Id>(&mut conn).await.optional()?;
        let Some(target) = target else {
            return Ok(false);
        };
        let active = diesel::sql_query(format!("SELECT ({base}) AS allowed"))
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .get_result::<Answer>(&mut conn)
            .await?;
        return Ok(active.allowed
            && crate::server::posts::can_view_note_with(
                &mut conn,
                Some(&job.actor_id),
                &target.id,
            )
            .await
            .map_err(err)?);
    }

    if kind == "Update" && job.activity["object"]["type"] == "Question" {
        let Some(note) = super::identity::resolve_note(
            &mut conn,
            job.activity["object"]["id"].as_str().unwrap_or_default(),
        )
        .await?
        else {
            return Ok(false);
        };

        let query=format!("SELECT ({base})
            AND EXISTS(SELECT FROM notes n JOIN note_polls p ON p.note_id=n.id
                       WHERE n.id=$3 AND n.author_id=$1 AND n.deleted_at IS NULL)
            AND EXISTS(SELECT FROM federation_object_recipients WHERE note_id=$3 AND inbox_uri=$2)
            AND NOT EXISTS(
                SELECT FROM federation_object_recipients r JOIN notes n ON n.id=r.note_id JOIN accounts a ON a.id=r.account_id
                WHERE n.id=$3 AND r.inbox_uri=$2 AND (a.is_suspended OR NOT federation_contact_allowed(a.host,true)
                    OR EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$1),($1,a.id)))
                    OR NOT (EXISTS(SELECT FROM misskey_note_recipients WHERE note_id=$3 AND account_id=a.id)
                        OR (n.visibility<>'specified' AND EXISTS(SELECT FROM follows WHERE follower_id=a.id AND followee_id=n.audience_id))
                        OR (n.visibility IN ('public','home') AND (
                            EXISTS(SELECT FROM note_poll_votes WHERE note_id=$3 AND account_id=a.id)
                            OR EXISTS(SELECT FROM note_mentions WHERE note_id=$3 AND account_id=a.id)
                            OR EXISTS(SELECT FROM notes parent WHERE parent.id=n.reply_to AND parent.author_id=a.id))))))
            AS allowed");
        return Ok(diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(&note)
            .get_result::<Answer>(&mut conn)
            .await?
            .allowed);
    }

    if kind == "Create" {
        let object = job
            .activity
            .get("object")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
            .context("missing Create object")?;
        let id = super::identity::resolve_note(&mut conn, object)
            .await?
            .context("invalid local note URI")?;
        let query=format!("SELECT ({base}) AND EXISTS(SELECT 1 FROM federation_object_recipients r JOIN notes n ON n.id=r.note_id WHERE n.id=$3 AND n.author_id=$1 AND n.deleted_at IS NULL AND r.inbox_uri=$2) AND NOT EXISTS(SELECT 1 FROM federation_object_recipients r JOIN notes n ON n.id=r.note_id JOIN accounts a ON a.id=r.account_id WHERE n.id=$3 AND r.inbox_uri=$2 AND (a.is_suspended OR EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=$1 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$1)) OR (n.visibility='followers' AND NOT EXISTS(SELECT 1 FROM follows WHERE follower_id=a.id AND followee_id=n.audience_id)) OR (n.visibility='specified' AND NOT EXISTS(SELECT FROM misskey_note_recipients g WHERE g.note_id=n.id AND g.account_id=a.id)) OR (n.visibility IN ('public','home') AND NOT EXISTS(SELECT 1 FROM follows WHERE follower_id=a.id AND followee_id=n.audience_id) AND NOT EXISTS(SELECT 1 FROM note_mentions WHERE note_id=n.id AND account_id=a.id) AND NOT EXISTS(SELECT 1 FROM notes p WHERE p.id=n.reply_to AND p.author_id=a.id)))) AS allowed");
        let result = diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(id)
            .get_result::<Answer>(&mut conn)
            .await?;
        return Ok(result.allowed);
    }

    if kind == "Follow" {
        let id = job
            .activity
            .get("id")
            .and_then(Value::as_str)
            .context("missing Follow id")?;
        let query=format!("SELECT ({base}) AND EXISTS(SELECT 1 FROM federation_follows WHERE follower_id=$1 AND follow_uri=$3 AND state='pending') AS allowed");
        let result = diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(id)
            .get_result::<Answer>(&mut conn)
            .await?;
        return Ok(result.allowed);
    }

    if kind == "Like" || kind == "EmojiReact" {
        let id = job
            .activity
            .get("id")
            .and_then(Value::as_str)
            .context("missing reaction id")?;
        let query=format!("SELECT ({base}) AND EXISTS(SELECT 1 FROM federation_local_reactions r JOIN notes n ON n.id=r.note_id WHERE r.account_id=$1 AND r.activity_uri=$3 AND n.deleted_at IS NULL) AS allowed");
        let result = diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(id)
            .get_result::<Answer>(&mut conn)
            .await?;
        return Ok(result.allowed);
    }

    if kind == "Reject" {
        let object = job
            .activity
            .get("object")
            .context("missing rejected Follow")?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .context("missing rejected Follow id")?;
        let follower = object
            .get("actor")
            .and_then(Value::as_str)
            .context("missing rejected follower")?;
        let followee = object
            .get("object")
            .and_then(Value::as_str)
            .context("missing rejected followee")?;
        if super::identity::actor(&mut conn, &job.actor_id).await?.uri != followee {
            return Ok(false);
        }
        let check=diesel::sql_query("SELECT EXISTS(SELECT FROM federation_actors a WHERE a.actor_uri=$1 AND a.inbox_uri=$2 AND NOT EXISTS(SELECT FROM federation_follows f WHERE f.follower_id=a.account_id AND f.followee_id=$3 AND f.follow_uri=$4)) AS allowed")
            .bind::<Text,_>(follower).bind::<Text,_>(&job.inbox_uri).bind::<Text,_>(&job.actor_id).bind::<Text,_>(id).get_result::<Answer>(&mut conn).await?;
        return Ok(check.allowed);
    }

    if kind == "Accept" {
        let follow = job
            .activity
            .get("object")
            .context("missing accepted Follow")?;
        let follow = follow
            .as_str()
            .or_else(|| follow.get("id").and_then(Value::as_str))
            .context("missing accepted Follow id")?;
        let query = format!("SELECT ({base}) AND EXISTS(SELECT 1 FROM federation_follows f JOIN follows active ON active.follower_id=f.follower_id AND active.followee_id=f.followee_id JOIN federation_actors remote ON remote.account_id=f.follower_id JOIN accounts a ON a.id=f.follower_id WHERE f.follow_uri=$3 AND f.followee_id=$1 AND f.state='accepted' AND remote.inbox_uri=$2 AND NOT a.is_suspended AND NOT EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=$1 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$1))) AS allowed");
        let result = diesel::sql_query(query)
            .bind::<Text, _>(&job.actor_id)
            .bind::<Text, _>(&job.inbox_uri)
            .bind::<Text, _>(follow)
            .get_result::<Answer>(&mut conn)
            .await?;
        return Ok(result.allowed);
    }
    Ok(false)
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
