use super::db;
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Integer, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use reqwest::StatusCode;
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use url::{Host, Url};

diesel::table! {
    federation_peer_traffic (authority, direction) {
        authority -> Text,
        direction -> Text,
        success_count -> Int8,
        temporary_count -> Int8,
        rejected_count -> Int8,
        last_attempt_at -> Timestamptz,
        last_success_at -> Nullable<Timestamptz>,
        last_result -> Text,
        last_status -> Nullable<Int4>,
        resend_not_before -> Nullable<Timestamptz>,
        failure_streak -> Int4,
    }
}

diesel::define_sql_function! { fn federation_peer_ready(uri: Text) -> Bool; }
diesel::define_sql_function! {
    fn federation_peer_deferred_until(uri: Text, scheduled: diesel::sql_types::Timestamptz) -> diesel::sql_types::Timestamptz;
}
diesel::define_sql_function! { fn federation_peer_publish_room(uri: Text) -> Bool; }
diesel::define_sql_function! { fn federation_peer_prune() -> BigInt; }
diesel::define_sql_function! { fn federation_peer_sent(peer: Text, outcome: Text, status: Nullable<Integer>, retry_seconds: Integer) -> Bool; }
diesel::define_sql_function! { fn federation_peer_received(samples: Jsonb) -> BigInt; }

#[derive(PartialEq, Eq, Hash)]
pub(super) struct Authority(String);

impl Authority {
    pub(super) fn into_string(self) -> String {
        self.0
    }

    pub(super) fn from_url(url: &Url) -> Option<Self> {
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let host = url.host_str()?.trim_end_matches('.');
        if matches!(url.host()?, Host::Domain(_))
            && (host.is_empty()
                || host.len() > 253
                || !host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                }))
        {
            return None;
        }
        Some(Self(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }))
    }
}

#[cfg(test)]
pub(super) fn slots_full(peer: &Authority) -> bool {
    ACTIVE.lock().unwrap().get(&peer.0)
        == Some(&peer_slots(
            crate::server::config().limits.inbox_concurrency,
        ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Outcome {
    Success,
    Temporary,
    Rejected,
}

impl Outcome {
    pub(super) fn from_status(status: StatusCode) -> Self {
        if status.is_success() {
            Self::Success
        } else if super::fetch::retryable_status(status) {
            Self::Temporary
        } else {
            Self::Rejected
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Temporary => "temporary",
            Self::Rejected => "rejected",
        }
    }
}

pub(super) async fn sent(
    conn: &mut AsyncPgConnection,
    peer: &Authority,
    outcome: Outcome,
    status: Option<StatusCode>,
    retry_seconds: i32,
) -> QueryResult<()> {
    let status = status
        .map(|s| i32::from(s.as_u16()))
        .filter(|s| (100..=599).contains(s));
    diesel::select(federation_peer_sent(
        &peer.0,
        outcome.as_str(),
        status,
        retry_seconds,
    ))
    .get_result::<bool>(conn)
    .await?;
    Ok(())
}

// Only verified requests enter this map. Empty entries are removed on every exit, including timeout.
fn peer_slots(global: usize) -> usize {
    (global / 4).max(1)
}
static ACTIVE: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);
pub(super) struct Admission<'a>(&'a Authority);

impl<'a> Admission<'a> {
    pub(super) fn acquire(peer: &'a Authority) -> Option<Self> {
        let mut active = ACTIVE.lock().expect("peer admission lock");
        if let Some(count) = active.get_mut(&peer.0) {
            if *count >= peer_slots(crate::server::config().limits.inbox_concurrency) {
                return None;
            }
            *count += 1;
        } else {
            active.insert(peer.0.clone(), 1);
        }
        Some(Self(peer))
    }
}
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().expect("peer admission lock");
        let count = active.get_mut(&self.0 .0).expect("active verified peer");
        *count -= 1;
        if *count == 0 {
            active.remove(&self.0 .0);
        }
    }
}

#[derive(Serialize)]
struct Received {
    success_count: i64,
    temporary_count: i64,
    rejected_count: i64,
    last_attempt_at: DateTime<Utc>,
    last_success_at: Option<DateTime<Utc>>,
    last_result: Outcome,
    last_status: u16,
}

type Batch = HashMap<Authority, Received>;
const BATCH_PEERS: usize = 256;
static PENDING: LazyLock<Mutex<Batch>> = LazyLock::new(|| {
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let batch = std::mem::take(&mut *PENDING.lock().expect("peer observation lock"));
            if !batch.is_empty() {
                flush(batch).await;
            }
        }
    });
    Mutex::default()
});

fn take_full(batch: &mut Batch, peer: &Authority) -> Option<Batch> {
    (batch.len() >= BATCH_PEERS && !batch.contains_key(peer)).then(|| std::mem::take(batch))
}

pub(super) async fn received(peer: Authority, status: StatusCode) {
    let full = {
        let mut batch = PENDING.lock().expect("peer observation lock");
        let full = take_full(&mut batch, &peer);
        let stamp = Utc::now();
        let outcome = Outcome::from_status(status);
        let row = batch.entry(peer).or_insert(Received {
            success_count: 0,
            temporary_count: 0,
            rejected_count: 0,
            last_attempt_at: stamp,
            last_success_at: None,
            last_result: outcome,
            last_status: status.as_u16(),
        });
        match outcome {
            Outcome::Success => {
                row.success_count += 1;
                row.last_success_at = Some(stamp);
            }
            Outcome::Temporary => row.temporary_count += 1,
            Outcome::Rejected => row.rejected_count += 1,
        }
        row.last_attempt_at = stamp;
        row.last_result = outcome;
        row.last_status = status.as_u16();
        full
    };
    // Distinct-authority bursts drain under the inbox admission budget, never spawn extra tasks.
    if let Some(batch) = full {
        flush(batch).await;
    }
}

async fn flush(batch: Batch) {
    #[derive(Serialize)]
    struct Sample<'a> {
        authority: &'a str,
        #[serde(flatten)]
        counts: &'a Received,
    }
    let write = async {
        use serde::Serializer;
        let samples =
            serde_json::value::Serializer.collect_seq(batch.iter().map(|(key, counts)| {
                Sample {
                    authority: &key.0,
                    counts,
                }
            }))?;
        let mut conn = db::connection()
            .await
            .map_err(|_| anyhow::anyhow!("peer observation storage unavailable"))?;
        diesel::select(federation_peer_received(samples))
            .get_result::<i64>(&mut conn)
            .await?;
        Ok::<_, anyhow::Error>(())
    };
    // Observations cannot change an already committed inbox response or retry a possibly committed increment.
    if !matches!(
        tokio::time::timeout(Duration::from_secs(2), write).await,
        Ok(Ok(()))
    ) {
        tracing::warn!("federation receive observation batch unavailable");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_peer_authority_excludes_private_url_parts() {
        let peer = |s: &str| Authority::from_url(&Url::parse(s).unwrap()).map(|x| x.0);
        assert_eq!(
            peer("https://PEER.example.:443/opaque?box=one").as_deref(),
            Some("peer.example")
        );
        assert_eq!(
            peer("http://[::1]:8123/test").as_deref(),
            Some("[::1]:8123")
        );
        assert!(peer("https://user@peer.example/inbox").is_none());
        assert!(peer("https://peer.example/#fragment").is_none());
    }

    #[test]
    fn peer_capacity_scales_with_global_capacity() {
        assert_eq!(peer_slots(1), 1);
        assert_eq!(peer_slots(3), 1);
        assert_eq!(peer_slots(16), 4);
        assert_eq!(peer_slots(100), 25);
    }

    #[test]
    fn verified_peer_admission_leaves_other_senders_capacity() {
        use clap::Parser;
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let a = Authority("sender-a.example".into());
        let b = Authority("sender-b.example".into());
        let mut permits = (0..peer_slots(crate::server::config().limits.inbox_concurrency))
            .map(|_| Admission::acquire(&a).unwrap())
            .collect::<Vec<_>>();
        assert!(Admission::acquire(&a).is_none());
        let _other = Admission::acquire(&b).unwrap();
        permits.pop();
        assert!(Admission::acquire(&a).is_some());
    }
}
