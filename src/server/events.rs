pub(crate) mod monitoring;
pub(crate) mod stream_metrics;

use super::{
    auth, db,
    schema::{accounts, blocks, follows, mutes, notes, outbox, renote_mutes},
    sql::federation_has_rule,
};
use crate::live::{LiveEvent, HEARTBEAT_MILLIS};
use async_nats::jetstream::{self, consumer::PullConsumer};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::body::Bytes;
use dioxus::{fullstack::ServerEvents, prelude::ServerFnError};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::future::Future;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::Duration;
use tokio::sync::broadcast;

struct Events {
    client: async_nats::Client,
    jetstream: jetstream::Context,
    revision: jetstream::kv::Store,
    changes: broadcast::Sender<Arc<Change>>,
    cursor: Arc<Mutex<u64>>,
}
static EVENTS: OnceLock<Events> = OnceLock::new();
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
const REVISION_BYTES: usize = 1024;
const DISPATCH_BATCH: i64 = 32;
pub(super) const ACCOUNT_WITHDRAWN: &str = "account.withdrawn";

fn err(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(error.to_string())
}

pub async fn initialize() -> anyhow::Result<()> {
    initialize_with(&super::config().nats_url).await
}

fn validate_jobs_stream(cfg: &jetstream::stream::Config) -> anyhow::Result<()> {
    // The creation default is not a ceiling for operator-provisioned storage.
    anyhow::ensure!(
        cfg.retention == jetstream::stream::RetentionPolicy::WorkQueue
            && cfg.discard == jetstream::stream::DiscardPolicy::New
            && cfg.storage == jetstream::stream::StorageType::File
            && cfg.max_age.is_zero()
            && !cfg.no_ack
            && cfg.subjects == ["nyatilake.jobs.>"]
            && cfg.max_bytes > 0,
        "NYATILAKE_JOBS configuration differs from the required durable queue policy"
    );
    Ok(())
}

fn validate_effects_consumer(cfg: &jetstream::consumer::Config) -> anyhow::Result<()> {
    anyhow::ensure!(
        cfg.ack_policy == jetstream::consumer::AckPolicy::Explicit
            && cfg.max_ack_pending > 0
            && cfg.max_deliver <= 0
            && cfg.filter_subject.is_empty()
            && cfg.filter_subjects.is_empty(),
        "effects consumer configuration differs from the required acknowledgement policy"
    );
    Ok(())
}

async fn initialize_with(nats_url: &str) -> anyhow::Result<()> {
    if EVENTS.get().is_some() {
        return Ok(());
    }

    let (changes, _) = broadcast::channel(256);
    let reconnect_changes = changes.clone();
    let client = async_nats::ConnectOptions::new()
        .connection_timeout(Duration::from_secs(3))
        .event_callback(move |event| {
            let changes = reconnect_changes.clone();
            async move {
                if matches!(
                    event,
                    async_nats::Event::Connected | async_nats::Event::SlowConsumer(_)
                ) {
                    let _ = changes.send(Arc::new(Change {
                        reset: true,
                        ..Default::default()
                    }));
                }
            }
        })
        .connect(nats_url)
        .await
        .map_err(err)?;

    let jetstream = jetstream::new(client.clone());
    let stream = jetstream
        .get_or_create_stream(jetstream::stream::Config {
            name: "NYATILAKE_JOBS".into(),
            subjects: vec!["nyatilake.jobs.>".into()],
            max_bytes: 64 * 1024 * 1024,
            max_message_size: 64 * 1024,
            retention: jetstream::stream::RetentionPolicy::WorkQueue,
            discard: jetstream::stream::DiscardPolicy::New,
            storage: jetstream::stream::StorageType::File,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .map_err(err)?;

    validate_jobs_stream(&stream.cached_info().config)?;

    let revision = match jetstream.get_key_value("NYATILAKE_RUNTIME").await {
        Ok(kv) => kv,
        Err(_) => jetstream
            .create_key_value(jetstream::kv::Config {
                bucket: "NYATILAKE_RUNTIME".into(),
                history: 1,
                max_bytes: 64 * 1024,
                max_value_size: REVISION_BYTES as i32,
                ..Default::default()
            })
            .await
            .map_err(err)?,
    };

    let mut subscription = client.subscribe("nyatilake.live").await.map_err(err)?;
    let initial_revision = revision
        .entry("revision")
        .await
        .map_err(err)?
        .map_or(0, |entry| entry.revision);
    let cursor = Arc::new(Mutex::new(initial_revision));

    let tx = changes.clone();
    let current = cursor.clone();
    tokio::spawn(async move {
        while let Some(message) = subscription.next().await {
            if let Ok(change) = serde_json::from_slice::<Change>(&message.payload) {
                deliver_revision(&tx, &current, change).await;
            }
        }
    });
    // KV preserves the last change across process/network loss. A missing revision
    // becomes one reset, never a silently missed update or browser polling.

    let kv = revision.clone();
    let tx = changes.clone();
    let current = cursor.clone();
    tokio::spawn(async move {
        loop {
            let after = *current.lock().unwrap() + 1;
            if let Ok(mut entries) = kv.watch_from_revision("revision", after).await {
                while let Some(entry) = entries.next().await {
                    match entry {
                        Ok(entry) => {
                            let mut change = serde_json::from_slice::<Change>(&entry.value)
                                .unwrap_or_else(|_| Change {
                                    reset: true,
                                    ..Default::default()
                                });
                            change.revision = entry.revision;
                            deliver_revision(&tx, &current, change).await;
                        }
                        Err(_) => break,
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    EVENTS
        .set(Events {
            client,
            jetstream,
            revision,
            changes,
            cursor,
        })
        .map_err(|_| anyhow::anyhow!("events initialized twice"))?;
    Ok(())
}

// Best-effort operations signal after PostgreSQL commits a new cooldown.
// Treat this empty Core NATS message as an alert, never as budget state.
pub(super) async fn signal_login_limited() {
    if let Some(events) = EVENTS.get() {
        let _ = tokio::time::timeout(
            Duration::from_millis(50),
            events
                .client
                .publish("nyatilake.auth.login.limited", Bytes::new()),
        )
        .await;
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Change {
    revision: u64,
    reset: bool,
    kind: String,
    note_id: String,
    author_id: String,
    audience_id: String,
    visibility: String,
    author_local: bool,
    global_candidate: bool,
    reply_to: Option<String>,
    reply_author: Option<String>,
    pure_renote: bool,
    renote_author: Option<String>,
    explicit_recipients: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recover_audience: Option<String>,
    parent_public: bool,
    actor_id: String,
    target_id: String,
    account_id: String,
}

fn audience_digest(recipients: &[String]) -> String {
    let mut digest = Sha256::new();
    for id in recipients {
        digest.update(id.as_bytes());
        digest.update([0]);
    }
    data_encoding::HEXLOWER.encode(&digest.finalize())
}

async fn local_recipients(
    conn: &mut diesel_async::AsyncPgConnection,
    note_id: &str,
) -> diesel::QueryResult<Vec<String>> {
    use super::schema::misskey_note_recipients as recipients;
    recipients::table
        .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
        .filter(recipients::note_id.eq(note_id))
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .order(recipients::account_id.asc())
        .select(recipients::account_id)
        .load(conn)
        .await
}

async fn deliver_revision(
    tx: &broadcast::Sender<Arc<Change>>,
    cursor: &Mutex<u64>,
    mut change: Change,
) {
    if let Some(digest) = change.recover_audience.take() {
        if change.revision <= *cursor.lock().unwrap() {
            return;
        }
        let recipients = match db::connection().await {
            Ok(mut conn) => local_recipients(&mut conn, &change.note_id).await.ok(),
            Err(_) => None,
        };
        if let Some(ids) = recipients.filter(|ids| audience_digest(ids) == digest) {
            change.explicit_recipients = ids;
            change.reset = false;
        } else {
            change = Change {
                reset: true,
                revision: change.revision,
                ..Default::default()
            };
        }
    }
    deliver(tx, cursor, change);
}

fn retained_payload(change: &mut Change) -> serde_json::Result<Vec<u8>> {
    let full = serde_json::to_vec(&change)?;
    if full.len() <= REVISION_BYTES {
        return Ok(full);
    }
    if !change.reset && !change.note_id.is_empty() && !change.explicit_recipients.is_empty() {
        let audience = std::mem::take(&mut change.explicit_recipients);
        change.recover_audience = Some(audience_digest(&audience));
        change.reset = true;
        let retained = serde_json::to_vec(&change);
        change.reset = false;
        change.recover_audience = None;
        change.explicit_recipients = audience;
        let retained = retained?;
        if retained.len() <= REVISION_BYTES {
            return Ok(retained);
        }
    }
    Ok(br#"{"reset":true}"#.to_vec())
}

fn deliver(changes: &broadcast::Sender<Arc<Change>>, cursor: &Mutex<u64>, mut change: Change) {
    let mut current = cursor.lock().unwrap();
    if change.revision <= *current {
        return;
    }
    change.reset |= change.revision > current.saturating_add(1);
    change.explicit_recipients.sort_unstable();
    *current = change.revision;
    let _ = changes.send(Arc::new(change));
}

#[derive(Default)]
struct Interests {
    following: HashSet<String>,
    hide_replies: HashSet<String>,
    renote_mutes: HashSet<String>,
    blocked: HashSet<String>,
    muted: HashSet<String>,
}

fn scoped(change: &Change, account: &str, interests: &Interests) -> LiveEvent {
    let following = &interests.following;
    let addressed = change
        .explicit_recipients
        .binary_search_by(|id| id.as_str().cmp(account))
        .is_ok();
    let mut event = LiveEvent {
        kind: "changed".into(),
        revision: change.revision,
        reset: change.reset,
        ..Default::default()
    };
    if change.kind == "extensions.changed" {
        event.extensions = true;
        return event;
    }

    if change.kind == "bookmark.changed" {
        if change.account_id == account {
            event.bookmarks = true;
            if !change.target_id.is_empty() {
                event.note_ids.push(change.target_id.clone());
            }
        }
        return event;
    }

    if change.kind == "profile.pins.changed" {
        event.profile_pins = !interests.blocked.contains(&change.author_id);
        if change.author_id == account && !change.target_id.is_empty() {
            event.note_ids.push(change.target_id.clone());
        }
        return event;
    }

    if change.account_id == account {
        event.notifications = change.kind.starts_with("notification")
            && !interests.blocked.contains(&change.actor_id)
            && !interests.muted.contains(&change.actor_id);
        event.account = change.kind == "settings.updated";
    }

    event.follow_requests = (matches!(change.kind.as_str(), "follow.changed" | "follow.request")
        && (change.actor_id == account || change.target_id == account))
        || (change.kind == "relationship.changed" && change.account_id == account);

    if change.kind == "follow.changed" && change.actor_id == account {
        event.home = true;
        event.reset = true; // Revoked visibility also invalidates already loaded pages.
    }
    if change.kind == "relationship.changed" && change.account_id == account {
        event.reset = true;
    }

    let visible = !interests.blocked.contains(&change.author_id)
        && !change.note_id.is_empty()
        && match change.visibility.as_str() {
            "public" | "home" => true,
            "followers" => {
                change.author_id == account
                    || change.audience_id == account
                    || following.contains(&change.audience_id)
                    || addressed
            }
            "specified" => change.author_id == account || addressed,
            _ => false,
        };

    if visible {
        if change.kind == "note.created" {
            let timeline_allowed = !interests.muted.contains(&change.author_id)
                && !(change.pure_renote
                    && (interests.renote_mutes.contains(&change.author_id)
                        || change.renote_author.as_ref().is_some_and(|id| {
                            interests.blocked.contains(id) || interests.muted.contains(id)
                        })));
            let reply_allowed = change.reply_to.is_none()
                || !interests.hide_replies.contains(&change.author_id)
                || change
                    .reply_author
                    .as_deref()
                    .is_some_and(|parent| parent == account || parent == change.author_id);
            event.home = timeline_allowed
                && (change.author_id == account
                    || change.visibility == "specified" && addressed
                    || following.contains(&change.author_id) && reply_allowed);
            event.local = timeline_allowed && change.visibility == "public" && change.author_local;
            event.global =
                timeline_allowed && change.visibility == "public" && change.global_candidate;
        }

        if change.kind == "note.deleted" {
            event.deleted_ids.push(change.note_id.clone());
        } else if change.kind != "note.created" {
            event.note_ids.push(change.note_id.clone());
        }

        // Parent visibility can differ. Its body is fetched only if already
        // mounted; lookup_notes applies the current database permission again.
        if change.parent_public
            && !change
                .reply_author
                .as_ref()
                .is_some_and(|id| interests.blocked.contains(id))
        {
            if let Some(parent) = &change.reply_to {
                event.note_ids.push(parent.clone());
            }
        }
    }
    event
}

async fn interests(account: &str) -> Result<Interests, ServerFnError> {
    let mut conn = db::connection().await?;
    let subscriptions = follows::table
        .filter(follows::follower_id.eq(account))
        .select((follows::followee_id, follows::with_replies))
        .load::<(String, bool)>(&mut conn)
        .await
        .map_err(db::internal)?;

    let hide_replies = subscriptions
        .iter()
        .filter(|(_, replies)| !replies)
        .map(|(id, _)| id.clone())
        .collect();
    let following = subscriptions.into_iter().map(|(id, _)| id).collect();

    let renote_mutes = renote_mutes::table
        .filter(renote_mutes::muter_id.eq(account))
        .select(renote_mutes::muted_id)
        .load::<String>(&mut conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    let blocked = blocks::table
        .filter(
            blocks::blocker_id
                .eq(account)
                .or(blocks::blocked_id.eq(account)),
        )
        .select((blocks::blocker_id, blocks::blocked_id))
        .load::<(String, String)>(&mut conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .map(|(by, target)| if by == account { target } else { by })
        .collect();

    let muted = mutes::table
        .filter(mutes::muter_id.eq(account))
        .select(mutes::muted_id)
        .load::<String>(&mut conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    Ok(Interests {
        following,
        hide_replies,
        renote_mutes,
        blocked,
        muted,
    })
}

pub fn spawn_worker() {
    if WORKER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }

    tokio::spawn(async {
        let mut last_publish_warning: Option<tokio::time::Instant> = None;
        loop {
            match dispatch().await {
                Ok(DispatchProgress::Unconfirmed { timed_out })
                    if last_publish_warning
                        .is_none_or(|last| last.elapsed() >= Duration::from_secs(30)) =>
                {
                    tracing::warn!(timed_out, "Outbox publish unconfirmed; retrying");
                    last_publish_warning = Some(tokio::time::Instant::now());
                }
                Ok(DispatchProgress::FullBatch) => {
                    last_publish_warning = None;
                    tokio::task::yield_now().await;
                    continue;
                }
                Ok(DispatchProgress::CaughtUp) => last_publish_warning = None,
                Err(_) => tracing::warn!("Outbox delivery delayed; retrying"),
                Ok(DispatchProgress::Unconfirmed { .. }) => {}
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });

    tokio::spawn(async {
        loop {
            if consume().await.is_err() {
                tracing::warn!("Live update consumer reconnecting");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    tokio::spawn(async {
        loop {
            if super::polls::expire().await.is_err() {
                tracing::warn!("Poll expiry will retry");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    tokio::spawn(super::federation::attachments::drain_legacy_cache());
    tokio::spawn(drain_cleanup("remote cache", super::remote_cache::cleanup));
    tokio::spawn(drain_cleanup(
        "stored objects",
        super::emojis::cleanup_objects,
    ));
    tokio::spawn(async {
        let mut idle = Duration::from_secs(5);
        loop {
            match super::media::cleanup_attachments().await {
                Ok(true) => {
                    idle = Duration::from_secs(5);
                    tokio::task::yield_now().await;
                    continue;
                }
                Ok(false) => {
                    tokio::time::sleep(idle).await;
                    idle = (idle * 2).min(Duration::from_secs(60));
                }
                Err(_) => {
                    tracing::warn!("Attachment cleanup will retry");
                    idle = Duration::from_secs(5);
                    tokio::time::sleep(idle).await;
                }
            }
        }
    });
    tokio::spawn(async {
        loop {
            if super::media::cleanup().await.is_err() {
                tracing::warn!("Delivered event and expired session cleanup will retry");
            }
            if super::site_icon::cleanup().await.is_err() {
                tracing::warn!("Server icon cleanup will retry");
            }
            if auth::login_budget::cleanup().await.is_err() {
                tracing::warn!("Login budget cleanup will retry");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

async fn drain_cleanup<F, E>(queue: &'static str, batch: impl Fn() -> F)
where
    F: Future<Output = Result<bool, E>>,
{
    loop {
        match batch().await {
            Ok(true) => {
                tokio::task::yield_now().await;
                continue;
            }
            Ok(false) => {}
            Err(_) => tracing::warn!(queue, "Cleanup will retry"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

enum DispatchProgress {
    CaughtUp,
    FullBatch,
    Unconfirmed { timed_out: bool },
}

async fn dispatch() -> anyhow::Result<DispatchProgress> {
    let events = EVENTS.get().expect("events initialized");
    let mut conn = db::connection().await.map_err(err)?;
    // Shared workers claim disjoint batches. Holding the row locks until the
    // publish acknowledgements and delivered markers commit closes the claim gap.

    (*conn)
        .transaction::<DispatchProgress, anyhow::Error, _>(async move |conn| {
            let rows: Vec<(String, String, serde_json::Value)> = outbox::table
                .filter(outbox::delivered_at.is_null())
                .order(outbox::created_at.asc())
                .limit(DISPATCH_BATCH)
                .for_update()
                .skip_locked()
                .select((outbox::id, outbox::event_type, outbox::payload))
                .load(conn)
                .await?;

            let mut progress = if rows.len() == DISPATCH_BATCH as usize {
                DispatchProgress::FullBatch
            } else {
                DispatchProgress::CaughtUp
            };
            let mut delivered = Vec::with_capacity(rows.len());
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);

            for (id, kind, payload) in rows {
                let mut headers = async_nats::HeaderMap::new();
                headers.insert("Nats-Msg-Id", id.clone());
                let published = tokio::time::timeout_at(deadline, async {
                    events
                        .jetstream
                        .publish_with_headers(
                            format!("nyatilake.jobs.{kind}"),
                            headers,
                            serde_json::to_vec(&payload).map_err(err)?.into(),
                        )
                        .await
                        .map_err(err)?
                        .await
                        .map_err(err)
                })
                .await;
                if !matches!(published, Ok(Ok(_))) {
                    progress = DispatchProgress::Unconfirmed {
                        timed_out: published.is_err(),
                    };
                    break;
                }
                delivered.push(id);
            }

            if !delivered.is_empty() {
                mark_delivered(conn, &delivered).await?;
            }
            Ok(progress)
        })
        .await
}

#[expect(
    clippy::disallowed_methods,
    reason = "Diesel cannot feed UPDATE RETURNING into a grouped second update in one round trip"
)]
async fn mark_delivered(
    conn: &mut diesel_async::AsyncPgConnection,
    ids: &[String],
) -> QueryResult<usize> {
    use diesel::sql_types::{Array, Text};

    diesel::sql_query(include_str!("events/mark_delivered.sql"))
        .bind::<Array<Text>, _>(ids)
        .execute(conn)
        .await
}

async fn consume() -> anyhow::Result<()> {
    let events = EVENTS.get().expect("events initialized");
    let stream = events
        .jetstream
        .get_stream("NYATILAKE_JOBS")
        .await
        .map_err(err)?;

    let consumer: PullConsumer = stream
        .get_or_create_consumer(
            "effects",
            jetstream::consumer::pull::Config {
                durable_name: Some("effects".into()),
                max_ack_pending: 64,
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ..Default::default()
            },
        )
        .await
        .map_err(err)?;

    validate_effects_consumer(&consumer.cached_info().config)?;

    let mut messages = consumer
        .stream()
        .max_messages_per_batch(32)
        .messages()
        .await
        .map_err(err)?;

    while let Some(message) = messages.next().await {
        let message = message.map_err(err)?;

        if message.subject.ends_with("media.delete") {
            let payload: serde_json::Value = serde_json::from_slice(&message.payload)?;
            let key = payload["storage_key"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("media job has no key"))?;
            super::media::delete_object(key)
                .await
                .inspect_err(|_| tracing::warn!("Attachment object deletion failed; retrying"))?;
            message.ack().await.map_err(err)?;
            continue;
        }

        let payload: serde_json::Value = serde_json::from_slice(&message.payload)?;
        let mut change: Change = serde_json::from_value(payload).map_err(err)?;
        change.kind = message
            .subject
            .strip_prefix("nyatilake.jobs.")
            .unwrap_or_default()
            .into();

        // Old queued events may predate the routing fields. Hydrate once in the
        // worker, rather than querying for every connected account.
        if !change.note_id.is_empty()
            && (change.visibility.is_empty()
                || change.kind == "note.created"
                || matches!(change.visibility.as_str(), "followers" | "specified")
                || change.reply_to.is_some())
        {
            let mut conn = db::connection().await.map_err(err)?;

            let row = notes::table
                .find(&change.note_id)
                .select((
                    notes::author_id,
                    notes::local_author,
                    notes::audience_id,
                    notes::visibility,
                    notes::reply_to,
                    notes::pure_renote,
                    notes::renote_of,
                ))
                .first::<(
                    String,
                    bool,
                    String,
                    String,
                    Option<String>,
                    bool,
                    Option<String>,
                )>(&mut conn)
                .await
                .optional()?;

            if let Some((
                author,
                local_author,
                audience,
                visibility,
                reply_to,
                pure_renote,
                renote_of,
            )) = row
            {
                change.author_local = local_author;
                change.author_id = author;
                change.audience_id = audience;
                change.visibility = visibility;

                change.global_candidate = change.kind == "note.created"
                    && change.visibility == "public"
                    && super::feeds::global::event_candidate(&mut conn, &change.note_id).await?;

                if let Some(parent) = &reply_to {
                    let metadata = notes::table
                        .inner_join(accounts::table)
                        .filter(notes::id.eq(parent))
                        .filter(notes::deleted_at.is_null())
                        .filter(accounts::is_suspended.eq(false))
                        .filter(diesel::dsl::not(federation_has_rule(
                            accounts::host,
                            "blocked",
                        )))
                        .select((notes::author_id, notes::visibility))
                        .first::<(String, String)>(&mut conn)
                        .await
                        .optional()?;
                    if let Some((author, visibility)) = metadata {
                        change.reply_author = Some(author);
                        change.parent_public = matches!(visibility.as_str(), "public" | "home");
                    }
                }

                if matches!(change.visibility.as_str(), "followers" | "specified") {
                    change.explicit_recipients =
                        local_recipients(&mut conn, &change.note_id).await?;
                }

                change.reply_to = reply_to;
                change.pure_renote = pure_renote;

                if let Some(target) = renote_of.filter(|_| pure_renote) {
                    change.renote_author = notes::table
                        .find(target)
                        .select(notes::author_id)
                        .first::<String>(&mut conn)
                        .await
                        .optional()?;
                }
            }
        }

        if change.visibility == "public"
            && !change.pure_renote
            && matches!(change.kind.as_str(), "note.created" | "note.edited")
        {
            super::link_cards::published(&change.note_id);
        }
        publish_change(&events.revision, &events.client, change, &message).await?;
    }

    Ok(())
}

async fn publish_change(
    store: &jetstream::kv::Store,
    client: &async_nats::Client,
    mut change: Change,
    job: &jetstream::Message,
) -> anyhow::Result<()> {
    let retained = Bytes::from(retained_payload(&mut change)?);
    change.revision = store.put("revision", retained.clone()).await.map_err(err)?;
    let mut live = serde_json::to_vec(&change)?;
    if live.len() > client.max_payload() {
        let mut marker: Change = serde_json::from_slice(&retained)?;
        marker.revision = change.revision;
        live = serde_json::to_vec(&marker)?;
    }
    client
        .publish("nyatilake.live", live.into())
        .await
        .map_err(err)?;
    job.ack().await.map_err(err)
}

pub async fn subscribe(
    account: String,
) -> Result<impl futures_util::Stream<Item = LiveEvent>, ServerFnError> {
    let events = EVENTS
        .get()
        .ok_or_else(|| auth::error(503, "실시간 연결을 준비하고 있습니다."))?;

    // Subscribe before loading interests to close the read/subscription race.
    let mut changes = events.changes.subscribe();
    let mut selected_interests = interests(&account).await?;

    let stream = async_stream::stream! {
        let revision = *events.cursor.lock().unwrap();
        yield LiveEvent {
            kind: "connected".into(), revision, reset: true, ..Default::default()
        };

        let mut heartbeat = tokio::time::interval(Duration::from_millis(u64::from(HEARTBEAT_MILLIS)));
        heartbeat.tick().await;

        loop {
            let first = tokio::select! {
                changed = changes.recv() => match changed {
                    Ok(change) => change,
                    Err(broadcast::error::RecvError::Lagged(_)) => Arc::new(Change { reset: true, ..Default::default() }),
                    Err(_) => break,
                },
                _ = heartbeat.tick() => {
                    yield LiveEvent { kind: "heartbeat".into(), ..Default::default() };
                    continue;
                }
            };

            let mut batch = vec![first];
            tokio::time::sleep(Duration::from_millis(50)).await;

            while batch.len() < 128 {
                match changes.try_recv() {
                    Ok(change) => batch.push(change),
                    Err(broadcast::error::TryRecvError::Lagged(_)) => {
                        batch.push(Arc::new(Change { reset: true, ..Default::default() }));
                        break;
                    },
                    Err(_) => break,
                }
            }
            if batch.iter().any(|change| change.kind == ACCOUNT_WITHDRAWN && change.account_id == account) {
                break;
            }
            if batch.iter().any(|change| change.reset || (change.kind == "follow.changed" && change.actor_id == account) || (change.kind == "relationship.changed" && change.account_id == account)) {
                match interests(&account).await { Ok(next) => selected_interests = next, Err(_) => break }
            }

            let mut event = LiveEvent { kind: "changed".into(), revision: 0, ..Default::default() };

            for change in batch {
                let selected = scoped(&change, &account, &selected_interests);
                event.revision = event.revision.max(change.revision);
                event.home |= selected.home;
                event.local |= selected.local;
                event.global |= selected.global;
                event.notifications |= selected.notifications;
                event.bookmarks |= selected.bookmarks;
                event.profile_pins |= selected.profile_pins;
                event.follow_requests |= selected.follow_requests;
                event.account |= selected.account;
                event.extensions |= selected.extensions;
                event.reset |= selected.reset;
                event.note_ids.extend(selected.note_ids);
                event.deleted_ids.extend(selected.deleted_ids);
            }

            event.note_ids.sort_unstable(); event.note_ids.dedup();
            event.deleted_ids.sort_unstable(); event.deleted_ids.dedup();

            if event.reset || event.home || event.local || event.global || event.notifications || event.bookmarks || event.profile_pins || event.follow_requests || event.account || event.extensions
                || !event.note_ids.is_empty() || !event.deleted_ids.is_empty() {
                yield event;
            }
        }
    };
    Ok(stream)
}

pub async fn stream(
    member: auth::request::Member,
) -> Result<ServerEvents<LiveEvent>, ServerFnError> {
    let account = member.user().id.clone();
    let updates = subscribe(account.clone()).await?;
    let stream = async_stream::stream! {
        futures_util::pin_mut!(updates);
        while let Some(event) = updates.next().await {
            if (event.reset || event.kind == "heartbeat")
                && !matches!(auth::user_from_session_hash(member.session_hash()).await, Ok(Some(_)))
            {
                break;
            }
            yield Ok::<_, dioxus::server::axum::BoxError>(event);
        }
    };
    Ok(ServerEvents::from_stream(stream_metrics::connection(
        &account, stream,
    )))
}

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn bookmarks_only_update_the_owners_stream() {
        let change = super::Change {
            kind: "bookmark.changed".into(),
            account_id: "owner".into(),
            target_id: "note".into(),
            ..Default::default()
        };
        let interests = super::Interests::default();
        let owner = super::scoped(&change, "owner", &interests);
        assert!(owner.invalidates_bookmarks());
        assert_eq!(owner.note_ids, ["note"]);
        assert!(!owner.notifications && !owner.home && !owner.local);
        let other = super::scoped(&change, "author", &interests);
        assert!(!other.invalidates_bookmarks() && other.note_ids.is_empty());
        assert!(!other.notifications && !other.home && !other.local && !other.reset);
    }

    use super::*;

    #[test]
    fn jetstream_jobs_stream_admits_larger_bounded_storage() {
        use jetstream::stream::{Config, DiscardPolicy, RetentionPolicy, StorageType};

        let mut cfg = Config {
            subjects: vec!["nyatilake.jobs.>".into()],
            retention: RetentionPolicy::WorkQueue,
            discard: DiscardPolicy::New,
            storage: StorageType::File,
            max_bytes: 256 * 1024 * 1024,
            // Existing streams may rely on the broker's payload limit.
            max_message_size: -1,
            ..Default::default()
        };
        validate_jobs_stream(&cfg).unwrap();

        for max_bytes in [0, -1] {
            assert!(validate_jobs_stream(&Config {
                max_bytes,
                ..cfg.clone()
            })
            .is_err());
        }
        assert!(validate_jobs_stream(&Config {
            storage: StorageType::Memory,
            ..cfg.clone()
        })
        .is_err());
        cfg.max_age = Duration::from_secs(3600);
        assert!(validate_jobs_stream(&cfg).is_err());
    }

    #[test]
    fn jetstream_effects_consumer_admits_larger_ack_capacity() {
        use jetstream::consumer::{AckPolicy, Config};

        let mut cfg = Config {
            ack_policy: AckPolicy::Explicit,
            max_ack_pending: 256,
            max_deliver: -1,
            ..Default::default()
        };
        validate_effects_consumer(&cfg).unwrap();

        for max_ack_pending in [0, -1] {
            assert!(validate_effects_consumer(&Config {
                max_ack_pending,
                ..cfg.clone()
            })
            .is_err());
        }
        cfg.filter_subjects = vec!["nyatilake.jobs.media.delete".into()];
        assert!(validate_effects_consumer(&cfg).is_err());
    }

    #[test]
    fn note_edit_echo_targets_the_note_without_reloading_bookmarks() {
        let mut change = Change {
            kind: "note.edited".into(),
            note_id: "note".into(),
            author_id: "author".into(),
            visibility: "public".into(),
            ..Default::default()
        };
        for viewer in ["author", "bookmark-owner"] {
            let event = scoped(&change, viewer, &Interests::default());
            assert_eq!(event.note_ids, ["note"]);
            assert!(!event.invalidates_bookmarks());
        }

        change.kind = "note.deleted".into();
        assert!(scoped(&change, "author", &Interests::default()).invalidates_bookmarks());

        change.kind = "relationship.changed".into();
        change.account_id = "bookmark-owner".into();
        assert!(scoped(&change, "bookmark-owner", &Interests::default()).invalidates_bookmarks());
    }

    #[test]
    fn pending_follow_events_refresh_both_participants() {
        let event = Change {
            kind: "follow.request".into(),
            actor_id: "requester".into(),
            target_id: "owner".into(),
            ..Default::default()
        };
        for viewer in ["owner", "requester"] {
            assert!(scoped(&event, viewer, &Interests::default()).follow_requests);
        }
        assert!(!scoped(&event, "other", &Interests::default()).follow_requests);
    }

    #[test]
    fn imported_direct_events_require_an_explicit_recipient() {
        let change = Change {
            kind: "note.deleted".into(),
            note_id: "direct".into(),
            author_id: "author".into(),
            audience_id: "author".into(),
            visibility: "specified".into(),
            explicit_recipients: vec!["recipient".into()],
            reply_to: Some("private-parent".into()),
            ..Default::default()
        };
        let mut interests = Interests::default();
        interests.following.insert("author".into());
        assert!(scoped(&change, "follower", &interests)
            .deleted_ids
            .is_empty());
        let created = Change {
            kind: "note.created".into(),
            ..change.clone()
        };
        assert!(scoped(&created, "recipient", &Interests::default()).home);
        assert!(!scoped(&created, "follower", &interests).home);
        let direct = scoped(&change, "recipient", &interests);
        assert_eq!(direct.deleted_ids, ["direct"]);
        assert!(direct.note_ids.is_empty());
        assert_eq!(
            scoped(&change, "author", &interests).deleted_ids,
            ["direct"]
        );
    }

    #[test]
    fn global_creation_routes_only_an_eligible_viewers_head_without_note_ids() {
        let mut change = Change {
            kind: "note.created".into(),
            note_id: "remote-public".into(),
            author_id: "stranger".into(),
            visibility: "public".into(),
            global_candidate: true,
            ..Default::default()
        };
        let viewer = Interests::default();
        let event = scoped(&change, "viewer", &viewer);
        assert!(event.global && !event.home && !event.local);
        assert!(event.note_ids.is_empty() && event.deleted_ids.is_empty());
        assert!(
            !scoped(
                &change,
                "viewer",
                &Interests {
                    muted: HashSet::from(["stranger".into()]),
                    ..Default::default()
                }
            )
            .global
        );
        assert!(
            !scoped(
                &change,
                "viewer",
                &Interests {
                    blocked: HashSet::from(["stranger".into()]),
                    ..Default::default()
                }
            )
            .global
        );
        change.pure_renote = true;
        change.renote_author = Some("original".into());
        assert!(
            !scoped(
                &change,
                "viewer",
                &Interests {
                    muted: HashSet::from(["original".into()]),
                    ..Default::default()
                }
            )
            .global
        );
        for visibility in ["home", "followers", "specified"] {
            change.visibility = visibility.into();
            assert!(!scoped(&change, "stranger", &viewer).global);
        }
        change.visibility = "public".into();
        change.global_candidate = false;
        assert!(!scoped(&change, "viewer", &viewer).global);
    }

    #[test]
    fn routing_preserves_follower_audience_and_notification_isolation() {
        let change = Change {
            kind: "note.created".into(),
            note_id: "note".into(),
            author_id: "author".into(),
            audience_id: "audience".into(),
            visibility: "followers".into(),
            author_local: true,
            ..Default::default()
        };
        let outsiders = Interests {
            following: HashSet::from(["author".into()]),
            ..Default::default()
        };
        assert!(!scoped(&change, "outsider", &outsiders).home);
        let insiders = Interests {
            following: HashSet::from(["author".into(), "audience".into()]),
            ..Default::default()
        };
        assert!(scoped(&change, "follower", &insiders).home);
        assert!(!scoped(&change, "follower", &insiders).local);

        let blocked = Interests {
            following: insiders.following.clone(),
            blocked: HashSet::from(["author".into()]),
            ..Default::default()
        };

        let reaction = Change {
            kind: "reaction.changed".into(),
            ..change.clone()
        };
        assert!(scoped(&reaction, "outsider", &outsiders)
            .note_ids
            .is_empty());
        assert!(scoped(&reaction, "follower", &blocked).note_ids.is_empty());

        let muted = Interests {
            following: insiders.following.clone(),
            muted: HashSet::from(["author".into()]),
            ..Default::default()
        };
        assert!(!scoped(&change, "follower", &muted).home);
        assert_eq!(scoped(&reaction, "follower", &muted).note_ids, ["note"]);

        let notice = Change {
            kind: "notifications.read".into(),
            account_id: "owner".into(),
            ..Default::default()
        };
        assert!(scoped(&notice, "owner", &Interests::default()).notifications);
        assert!(!scoped(&notice, "other", &Interests::default()).notifications);
    }

    #[test]
    fn imported_timeline_preferences_filter_replies_and_pure_renotes() {
        let interests = Interests {
            following: HashSet::from(["writer".into()]),
            hide_replies: HashSet::from(["writer".into()]),
            renote_mutes: HashSet::from(["writer".into()]),
            ..Default::default()
        };
        let mut change = Change {
            kind: "note.created".into(),
            note_id: "note".into(),
            visibility: "public".into(),
            author_local: true,
            author_id: "writer".into(),
            ..Default::default()
        };
        assert!(scoped(&change, "viewer", &interests).home);
        change.pure_renote = true;
        let renote = scoped(&change, "viewer", &interests);
        assert!(!renote.home && !renote.local);
        change.pure_renote = false;
        change.reply_to = Some("parent".into());
        change.reply_author = Some("other".into());
        let reply = scoped(&change, "viewer", &interests);
        assert!(!reply.home && reply.local);
        for parent in ["viewer", "writer"] {
            change.reply_author = Some(parent.into());
            assert!(scoped(&change, "viewer", &interests).home);
        }
    }

    #[tokio::test]
    async fn revision_gap_resets_and_core_kv_duplicate_is_ignored() {
        let (tx, mut rx) = broadcast::channel(2);
        let cursor = Mutex::new(10);
        deliver(
            &tx,
            &cursor,
            Change {
                revision: 11,
                ..Default::default()
            },
        );
        assert!(!rx.recv().await.unwrap().reset);
        deliver(
            &tx,
            &cursor,
            Change {
                revision: 11,
                ..Default::default()
            },
        );
        assert!(rx.try_recv().is_err());
        deliver(
            &tx,
            &cursor,
            Change {
                revision: 14,
                ..Default::default()
            },
        );
        assert!(rx.recv().await.unwrap().reset);
    }
    #[tokio::test]
    #[ignore = "requires an isolated NATS server in NYATILAKE_TEST_NATS_URL"]
    async fn retained_kv_change_recovers_a_disconnected_instance() {
        let client = async_nats::connect(std::env::var("NYATILAKE_TEST_NATS_URL").unwrap())
            .await
            .unwrap();
        let js = jetstream::new(client);
        let bucket = format!("LIVE_TEST_{}", uuid::Uuid::new_v4().simple());
        let kv = js
            .create_key_value(jetstream::kv::Config {
                bucket: bucket.clone(),
                history: 1,
                ..Default::default()
            })
            .await
            .unwrap();

        for _ in 0..3 {
            kv.put(
                "revision",
                serde_json::to_vec(&Change {
                    kind: "notifications.read".into(),
                    account_id: "owner".into(),
                    ..Default::default()
                })
                .unwrap()
                .into(),
            )
            .await
            .unwrap();
        }

        let mut watch = kv.watch_from_revision("revision", 1).await.unwrap();
        let entry = tokio::time::timeout(Duration::from_secs(3), watch.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        let (tx, mut rx) = broadcast::channel(2);
        let mut change: Change = serde_json::from_slice(&entry.value).unwrap();
        change.revision = entry.revision;
        deliver(&tx, &Mutex::new(0), change);
        let recovered = rx.recv().await.unwrap();
        assert!(recovered.reset);
        assert!(scoped(&recovered, "owner", &Interests::default()).notifications);
        assert!(!scoped(&recovered, "other", &Interests::default()).notifications);
        js.delete_key_value(bucket).await.unwrap();
    }
}
