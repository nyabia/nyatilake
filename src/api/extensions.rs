#[cfg(feature = "server")]
use crate::server::auth::request::Member;
use dioxus::prelude::*;

#[get("/api/extensions/attachment-actions", _: Member)]
pub async fn attachment_actions() -> Result<Vec<crate::extensions::AttachmentAction>, ServerFnError>
{
    use crate::server::extensions;
    extensions::attachment_actions().await
}

#[get("/api/extensions/deck-widgets", _: Member)]
pub async fn deck_widgets() -> Result<Vec<crate::extensions::DeckWidget>, ServerFnError> {
    use crate::server::extensions;
    extensions::deck_widgets().await
}
