use crate::models::profile_fields::{ProfileFieldInput, ProfileFieldsEditor};
#[cfg(feature = "server")]
use crate::server::auth::request::MemberMutation;
use dioxus::prelude::*;

#[post("/api/settings/profile/fields", member: MemberMutation)]
pub(crate) async fn save(
    account_id: String,
    revision: i64,
    fields: Vec<ProfileFieldInput>,
) -> Result<ProfileFieldsEditor, ServerFnError> {
    crate::server::profile_fields::save(&member.user().id, account_id, revision, fields).await
}
