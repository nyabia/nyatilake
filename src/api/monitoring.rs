use crate::models::{
    federation_peers::{PeerAction, PeerHistory, PeerPage, PeerRetirement},
    monitoring::{QueueFailure, QueueFailurePage, QueueHistory, QueueSnapshot},
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation};
use dioxus::prelude::*;

#[get("/api/admin/queues", admin: Admin)]
pub async fn queue_snapshot() -> Result<QueueSnapshot, ServerFnError> {
    crate::server::events::monitoring::snapshot(admin).await
}

#[get("/api/admin/queues/history", admin: Admin)]
pub(crate) async fn queue_history() -> Result<QueueHistory, ServerFnError> {
    crate::server::events::monitoring::queue_history(admin).await
}

#[post("/api/admin/queues/retry", admin: AdminMutation)]
pub async fn retry_delivery(sequence: i64, generation: i64) -> Result<(), ServerFnError> {
    crate::server::events::monitoring::retry(admin, sequence, generation).await
}

#[get("/api/admin/queues/failures?before", admin: Admin)]
pub async fn queue_failures(before: Option<i64>) -> Result<QueueFailurePage, ServerFnError> {
    crate::server::events::monitoring::failures(admin, before).await
}

#[get("/api/admin/queues/failures/{sequence}", admin: Admin)]
pub async fn queue_failure(sequence: i64) -> Result<QueueFailure, ServerFnError> {
    crate::server::events::monitoring::failure(admin, sequence).await
}

#[get("/api/admin/monitoring/peers?after&q&filter&sort", admin: Admin)]
pub(crate) async fn page(
    after: Option<String>,
    q: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
) -> Result<PeerPage, ServerFnError> {
    crate::server::events::monitoring::peer_page(
        admin,
        after.as_deref(),
        q.as_deref(),
        filter.as_deref(),
        sort.as_deref(),
    )
    .await
}

#[get("/api/admin/monitoring/peer-history?authority", admin: Admin)]
pub(crate) async fn peer_history(authority: Option<String>) -> Result<PeerHistory, ServerFnError> {
    crate::server::events::monitoring::peer_history(admin, authority.as_deref()).await
}

#[get("/api/admin/monitoring/peer-retirement?authority", admin: Admin)]
pub(crate) async fn peer_retirement(authority: String) -> Result<PeerRetirement, ServerFnError> {
    crate::server::federation::retirement::inspect(admin, &authority).await
}

#[post("/api/admin/monitoring/peer-retirement", admin: AdminMutation)]
pub(crate) async fn manage_peer(
    authority: String,
    action: PeerAction,
) -> Result<PeerRetirement, ServerFnError> {
    crate::server::federation::retirement::manage(admin, &authority, action).await
}
