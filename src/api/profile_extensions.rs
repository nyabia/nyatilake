use crate::{
    contracts::profile_extensions::{Change, Editor},
    models::account::Account,
};
use dioxus::prelude::*;

#[get("/api/settings/profile/editor")]
pub async fn editor() -> Result<Editor, ServerFnError> {
    crate::server::settings::profile::editor().await
}

#[post("/api/settings/profile/edit")]
pub async fn save(
    display_name: String,
    bio: String,
    revision: i64,
    changes: Vec<Change>,
) -> Result<Account, ServerFnError> {
    crate::server::settings::profile::save(display_name, bio, revision, changes).await
}
