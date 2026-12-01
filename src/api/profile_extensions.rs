use crate::{extensions::PropertyKind, models::{Account, ProfileFieldsEditor}};
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub iri: String,
    pub kind: PropertyKind,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Editor {
    pub account: Account,
    pub fields: Vec<Field>,
    #[serde(default)]
    pub profile_fields: ProfileFieldsEditor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub iri: String,
    /// None removes the attribute; false and the empty string are values.
    pub value: Option<serde_json::Value>,
}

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
