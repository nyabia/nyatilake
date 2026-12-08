use crate::models::{
    federation_peers::PeerPage,
    monitoring::{QueueFailure, QueueFailurePage, QueueSnapshot},
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation};
use dioxus::prelude::*;

#[get("/api/admin/queues", admin: Admin)]
pub async fn queue_snapshot() -> Result<QueueSnapshot, ServerFnError> {
    crate::server::events::monitoring::snapshot(admin).await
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

#[get("/api/admin/monitoring/peers?after&q", admin: Admin)]
pub(crate) async fn page(
    after: Option<String>,
    q: Option<String>,
) -> Result<PeerPage, ServerFnError> {
    crate::server::events::monitoring::peer_page(admin, after.as_deref(), q.as_deref()).await
}
