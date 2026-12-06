use crate::models::profile_fields::{ProfileFieldInput, ProfileFieldsEditor};
use dioxus::prelude::*;

#[post("/api/settings/profile/fields")]
pub(crate) async fn save(
    account_id: String,
    revision: i64,
    fields: Vec<ProfileFieldInput>,
) -> Result<ProfileFieldsEditor, ServerFnError> {
    crate::server::profile_fields::save(account_id, revision, fields).await
}
