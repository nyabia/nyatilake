use crate::extensions::AttachmentAction;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdminTabIcon {
    #[default]
    Package,
    ListChecks,
    Settings,
    Shield,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminPage {
    pub entry: String,
    pub label: String,
    pub icon: AdminTabIcon,
}

#[cfg(feature = "server")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminSettings {
    pub schema_version: i32,
    pub revision: i64,
    pub value: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub digest: String,
    pub enabled: bool,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub operations: Vec<crate::extensions::OperationsPoint>,
    pub properties: Vec<String>,
    pub attachment: Option<AttachmentAction>,
    pub admin_page: Option<AdminPage>,
}
