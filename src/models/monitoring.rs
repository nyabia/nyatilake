use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub pending: i64,
    pub retrying: i64,
    pub leased: i64,
    pub failed_last_hour: i64,
    pub cancelled_last_hour: i64,
    pub outbox: i64,
    pub oldest_due_seconds: Option<i64>,
    pub oldest_outbox_seconds: Option<i64>,
    pub nats: NatsConnection,
    pub effects: Option<ConsumerSnapshot>,
    pub deliveries: Option<ConsumerSnapshot>,
    /// Stable diagnostic code when the consumer view could not be read;
    /// never a raw error or address.
    #[serde(default)]
    pub effects_problem: Option<String>,
    #[serde(default)]
    pub deliveries_problem: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NatsConnection {
    Connected,
    Pending,
    Disconnected,
    Unavailable,
}

pub(crate) const QUEUE_SAMPLE_MINUTES: i64 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct QueueHistory {
    pub from: chrono::DateTime<chrono::Utc>,
    pub until: chrono::DateTime<chrono::Utc>,
    pub samples: Vec<QueueSample>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct QueueSample {
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub pending: i64,
    pub retrying: i64,
    pub leased: i64,
    pub failed_last_hour: i64,
    pub outbox: i64,
    pub effects_pending: Option<i64>,
    pub effects_acks: Option<i64>,
    pub deliveries_pending: Option<i64>,
    pub deliveries_acks: Option<i64>,
}

/// One federation delivery shown to administrators. No payload, URI, actor ID,
/// signature or body is exposed: only bounded stable codes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueFailure {
    pub sequence: i64,
    pub generation: i64,
    pub attempts: i32,
    /// Hostname only, without port, path or query.
    pub peer_host: Option<String>,
    pub activity_kind: String,
    pub reason: String,
    /// Stable state token: `failed`, `cancelled`, `retrying`, `leased`,
    /// `queued` or `delivered`.
    pub state: String,
    pub failed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub next_attempt_at: Option<chrono::DateTime<chrono::Utc>>,
    pub can_retry: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueFailurePage {
    pub items: Vec<QueueFailure>,
    pub next_before: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsumerSnapshot {
    pub messages: u64,
    pub pending: u64,
    pub awaiting_ack: usize,
    pub redelivered: usize,
    pub waiting: usize,
}
