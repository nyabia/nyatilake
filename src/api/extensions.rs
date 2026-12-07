use dioxus::prelude::*;

#[get("/api/extensions/attachment-actions")]
pub async fn attachment_actions() -> Result<Vec<crate::extensions::AttachmentAction>, ServerFnError>
{
    use crate::server::{auth, extensions};
    auth::ensure_local_actor(&auth::require_user().await?)?;
    extensions::attachment_actions().await
}

#[get("/api/extensions/deck-widgets")]
pub async fn deck_widgets() -> Result<Vec<crate::extensions::DeckWidget>, ServerFnError> {
    use crate::server::{auth, extensions};
    auth::ensure_local_actor(&auth::require_user().await?)?;
    extensions::deck_widgets().await
}
