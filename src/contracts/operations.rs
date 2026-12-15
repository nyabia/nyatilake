use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub users_per_web: i32,
    pub jobs_per_worker: i32,
    pub max_age_seconds: i32,
}

impl Limits {
    pub(crate) fn valid(&self) -> bool {
        (1..=1_000_000).contains(&self.users_per_web)
            && (1..=1_000_000).contains(&self.jobs_per_worker)
            && (1..=86_400).contains(&self.max_age_seconds)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub role: String,
    pub seen: chrono::DateTime<chrono::Utc>,
    pub fresh: bool,
    pub responsive: bool,
    pub scheduler_ms: i64,
    pub parallelism: i32,
    pub cpu_percent: Option<i32>,
    pub pool_used: i32,
    pub pool_limit: i32,
    pub pool_waiting: i32,
    pub resident_kib: Option<i64>,
    pub stream_connections: Option<i64>,
    pub stream_accounts: Option<i64>,
    pub stream_peak: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetSnapshot {
    pub sampled_at: chrono::DateTime<chrono::Utc>,
    pub active_users: i64,
    pub queue_depth: i64,
    pub queue_age: i64,
    pub web: i64,
    pub workers: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub sampled: Option<chrono::DateTime<chrono::Utc>>,
    pub current: bool,
    pub active_users: i64,
    pub queue_depth: i64,
    pub queue_age: i64,
    pub web: i64,
    pub workers: i64,
    pub nodes: Vec<Node>,
    pub limits: Option<Limits>,
    pub reason: String,
    pub ordinary_open: bool,
}
