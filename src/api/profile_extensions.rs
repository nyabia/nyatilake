#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use crate::{
    contracts::profile_extensions::{Change, Editor},
    models::account::Account,
};
use dioxus::prelude::*;

#[get("/api/settings/profile/editor", member: Member)]
pub async fn editor() -> Result<Editor, ServerFnError> {
    crate::server::settings::profile::editor(member.user()).await
}

#[post("/api/settings/profile/edit", member: MemberMutation)]
pub async fn save(
    display_name: String,
    bio: String,
    revision: i64,
    changes: Vec<Change>,
) -> Result<Account, ServerFnError> {
    crate::server::settings::profile::save(member.into_user(), display_name, bio, revision, changes)
        .await
}
