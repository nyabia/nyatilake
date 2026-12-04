use crate::models::federation_peers::PeerPage;
use dioxus::prelude::*;

#[get("/api/admin/monitoring/peers?after&q")]
pub(crate) async fn page(after: Option<String>, q: Option<String>) -> Result<PeerPage, ServerFnError> {
    crate::server::events::monitoring::peer_page(after.as_deref(), q.as_deref()).await
}
