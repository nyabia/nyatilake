use crate::models::{
    account::Account,
    relationships::{FollowRequestPage, Relationship},
};
use dioxus::prelude::*;

#[post("/api/follow")]
pub async fn set_follow(user_id: String, following: bool) -> Result<Account, ServerFnError> {
    crate::server::relationships::follows::follow(user_id, following).await
}

#[get("/api/follow-requests?before")]
pub async fn follow_requests(before: Option<String>) -> Result<FollowRequestPage, ServerFnError> {
    crate::server::relationships::requests(before).await
}

#[post("/api/follow-requests/respond")]
pub async fn respond_follow_request(
    request_id: String,
    approve: bool,
) -> Result<(), ServerFnError> {
    crate::server::relationships::respond(request_id, approve).await
}

#[post("/api/settings/follow-approval")]
pub async fn set_follow_locked(locked: bool) -> Result<bool, ServerFnError> {
    crate::server::relationships::set_locked(locked).await
}

#[get("/api/relationships/{user_id}")]
pub async fn relationship(user_id: String) -> Result<Relationship, ServerFnError> {
    let current = crate::server::auth::require_user().await?;
    crate::server::relationships::get_as(&current.id, &user_id).await
}

#[post("/api/relationships/resolve")]
pub async fn resolve_remote_actor(url: String) -> Result<Account, ServerFnError> {
    crate::server::federation::actor::resolve_remote_actor(url).await
}

#[post("/api/relationships")]
pub async fn set_relationship(
    user_id: String,
    blocked: Option<bool>,
    muted: Option<bool>,
) -> Result<Relationship, ServerFnError> {
    let current = crate::server::auth::mutation_user().await?;
    crate::server::relationships::set_as(user_id, blocked, muted, current).await
}
