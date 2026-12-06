use crate::{
    extensions::PropertyKind,
    models::{account::Account, profile_fields::ProfileFieldsEditor},
};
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
