use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_AUTHORITY_BYTES: usize = 260;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Success,
    Temporary,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Observation {
    pub success_count: i64,
    pub temporary_count: i64,
    pub rejected_count: i64,
    pub last_attempt_at: DateTime<Utc>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub last_result: Outcome,
    pub last_status: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerStatus {
    pub authority: String,
    pub closed: bool,
    pub outbound: Option<Observation>,
    pub inbound: Option<Observation>,
    /// Future outbound cooldown, not a scheduled delivery or a health verdict.
    pub next_outbound_retry_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerPage {
    pub items: Vec<PeerStatus>,
    pub next_after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerHistory {
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub samples: Vec<PeerHour>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerHour {
    pub bucket: DateTime<Utc>,
    pub outbound: Option<i64>,
    pub outbound_errors: Option<i64>,
    pub inbound: Option<i64>,
    pub inbound_errors: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "server", derive(diesel::QueryableByName))]
pub(crate) struct PeerCounts {
    #[cfg_attr(feature = "server", diesel(sql_type = diesel::sql_types::BigInt))]
    pub accounts: i64,
    #[cfg_attr(feature = "server", diesel(sql_type = diesel::sql_types::BigInt))]
    pub notes: i64,
    #[cfg_attr(feature = "server", diesel(sql_type = diesel::sql_types::BigInt))]
    pub media: i64,
    #[cfg_attr(feature = "server", diesel(sql_type = diesel::sql_types::BigInt))]
    pub follows: i64,
    #[cfg_attr(feature = "server", diesel(sql_type = diesel::sql_types::BigInt))]
    pub pending: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PeerRetirement {
    pub authority: String,
    pub closed: bool,
    pub counts: PeerCounts,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum PeerAction {
    Stop,
    Resume,
    Purge {
        confirmation: String,
        expected: PeerCounts,
    },
}

pub(crate) fn valid_prefix(value: &str) -> bool {
    value.len() <= MAX_AUTHORITY_BYTES
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'[' | b']')
        })
}
