use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropertyKind {
    Boolean,
    String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyCondition {
    pub iri: String,
    pub equals: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDescriptor {
    pub id: String,
    pub digest: String,
    pub generation: i64,
    pub module_url: Option<String>,
    pub when: Option<PropertyCondition>,
    pub avatar_ears: bool,
}

#[cfg(feature = "server")]
mod manifest;
#[cfg(feature = "server")]
pub(crate) use manifest::{Manifest, COMPOSER, PRESENTATION, PROFILE};
