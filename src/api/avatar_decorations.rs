#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use crate::{
    extensions::avatar_decorations::{Preset, Settings},
    models::account::Account,
};
use dioxus::prelude::*;

#[get("/api/settings/avatar-decoration", member: Member)]
pub(crate) async fn get_settings() -> Result<Option<Settings>, ServerFnError> {
    crate::server::extensions::avatar_decorations::settings(member.user()).await
}

#[post("/api/settings/avatar-decoration", member: MemberMutation)]
pub(crate) async fn save_settings(
    account_id: String,
    preset: Option<Preset>,
    publish: bool,
) -> Result<Account, ServerFnError> {
    crate::server::extensions::avatar_decorations::assign(
        member.user(),
        &account_id,
        preset,
        publish,
    )
    .await
}
