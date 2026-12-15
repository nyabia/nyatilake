use crate::contracts::operations::FleetSnapshot;
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, Member};
use dioxus::prelude::*;

#[get("/api/extensions/attachment-actions", _: Member)]
pub async fn attachment_actions() -> Result<Vec<crate::extensions::AttachmentAction>, ServerFnError>
{
    use crate::server::extensions;
    extensions::attachment_actions().await
}

#[get("/api/extensions/deck-widgets", member: Member)]
pub async fn deck_widgets() -> Result<Vec<crate::extensions::DeckWidget>, ServerFnError> {
    use crate::server::extensions;
    extensions::deck_widgets(member.user().is_admin).await
}

#[get("/api/extensions/server-status?digest", _: Admin)]
pub async fn server_status(digest: String) -> Result<Option<FleetSnapshot>, ServerFnError> {
    crate::server::operations::widget_snapshot(&digest).await
}
