use super::account::Account;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    #[serde(default)]
    pub follow_pending: bool,
    #[serde(default)]
    pub target_locked: bool,
    pub following: bool,
    pub blocked: bool,
    pub blocked_by: bool,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowRequest {
    pub id: String,
    pub account: Account,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowRequestPage {
    pub items: Vec<FollowRequest>,
    pub next_cursor: Option<String>,
}
