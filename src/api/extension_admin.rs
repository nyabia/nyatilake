use crate::extensions::AttachmentAction;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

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
}

#[get("/api/admin/extensions")]
pub async fn list() -> Result<Vec<Package>, ServerFnError> {
    use crate::server::{auth, db, extensions};
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    extensions::list_installed(&mut conn).await
}

#[post("/api/admin/extensions/state")]
pub async fn set_enabled(id: String, digest: String, enabled: bool) -> Result<(), ServerFnError> {
    use crate::server::{auth, db, extensions};
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    extensions::set_enabled(&mut conn, &id, &digest, enabled).await
}
