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
    pub effects: Option<ConsumerSnapshot>,
    pub deliveries: Option<ConsumerSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsumerSnapshot {
    pub messages: u64,
    pub pending: u64,
    pub awaiting_ack: usize,
    pub redelivered: usize,
    pub waiting: usize,
}
