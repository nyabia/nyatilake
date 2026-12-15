use crate::models::{
    account::Account,
    relationships::{FollowRequestPage, Relationship},
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use dioxus::prelude::*;

#[post("/api/follow", member: MemberMutation)]
pub async fn set_follow(user_id: String, following: bool) -> Result<Account, ServerFnError> {
    crate::server::relationships::follows::follow_as(user_id, following, member.into_user()).await
}

#[get("/api/follow-requests?before", member: Member)]
pub async fn follow_requests(before: Option<String>) -> Result<FollowRequestPage, ServerFnError> {
    crate::server::relationships::requests(&member.user().id, before).await
}

#[post("/api/follow-requests/respond", member: MemberMutation)]
pub async fn respond_follow_request(
    request_id: String,
    approve: bool,
) -> Result<(), ServerFnError> {
    crate::server::relationships::respond(member.user(), request_id, approve).await
}

#[post("/api/settings/follow-approval", member: MemberMutation)]
pub async fn set_follow_locked(
    locked: bool,
    expected_account_id: Option<String>,
) -> Result<bool, ServerFnError> {
    crate::server::relationships::set_locked(member.user(), locked, expected_account_id.as_deref())
        .await
}

#[get("/api/relationships/{user_id}", member: Member)]
pub async fn relationship(user_id: String) -> Result<Relationship, ServerFnError> {
    crate::server::relationships::get_as(&member.user().id, &user_id).await
}

#[post("/api/relationships/resolve", member: MemberMutation)]
pub async fn resolve_remote_actor(url: String) -> Result<Account, ServerFnError> {
    crate::server::federation::actor::resolve_remote_actor_as(url, member.into_user()).await
}

#[post("/api/relationships", member: MemberMutation)]
pub async fn set_relationship(
    user_id: String,
    blocked: Option<bool>,
    muted: Option<bool>,
) -> Result<Relationship, ServerFnError> {
    crate::server::relationships::set_as(user_id, blocked, muted, member.into_user()).await
}
