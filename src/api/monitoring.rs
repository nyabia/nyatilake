use crate::models::{
    federation_peers::PeerPage,
    monitoring::{QueueFailure, QueueFailurePage, QueueSnapshot},
};
use dioxus::prelude::*;

#[get("/api/admin/queues")]
pub async fn queue_snapshot() -> Result<QueueSnapshot, ServerFnError> {
    crate::server::events::monitoring::snapshot().await
}

#[post("/api/admin/queues/retry")]
pub async fn retry_delivery(sequence: i64, generation: i64) -> Result<(), ServerFnError> {
    crate::server::events::monitoring::retry(sequence, generation).await
}

#[get("/api/admin/queues/failures?before")]
pub async fn queue_failures(before: Option<i64>) -> Result<QueueFailurePage, ServerFnError> {
    crate::server::events::monitoring::failures(before).await
}

#[get("/api/admin/queues/failures/{sequence}")]
pub async fn queue_failure(sequence: i64) -> Result<QueueFailure, ServerFnError> {
    crate::server::events::monitoring::failure(sequence).await
}

#[get("/api/admin/monitoring/peers?after&q")]
pub(crate) async fn page(
    after: Option<String>,
    q: Option<String>,
) -> Result<PeerPage, ServerFnError> {
    crate::server::events::monitoring::peer_page(after.as_deref(), q.as_deref()).await
}
