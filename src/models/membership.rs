use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountMediaQuota {
    Inherit,
    Unlimited,
    Bytes(i64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminMember {
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    pub is_bot: bool,
    pub is_suspended: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminMemberPage {
    pub members: Vec<AdminMember>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignupInvitation {
    pub id: String,
    pub max_uses: i32,
    pub used_count: i32,
    pub revoked: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignupInvitationPage {
    pub invitations: Vec<SignupInvitation>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedSignupInvitation {
    pub id: String,
    pub url: String,
}
