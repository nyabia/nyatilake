use crate::contracts::extension_admin::{AdminSettings, Package};
use dioxus::prelude::*;
use serde_json::Value;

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

#[get("/api/admin/addins/{id}/settings?digest")]
pub async fn settings(id: String, digest: String) -> Result<AdminSettings, ServerFnError> {
    use crate::server::{auth, db, extensions};
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    extensions::get_admin_settings(&mut conn, &id, &digest).await
}

#[post("/api/admin/addins/{id}/settings?digest")]
pub async fn update_settings(
    id: String,
    digest: String,
    revision: i64,
    schema_version: Option<i32>,
    value: Value,
) -> Result<AdminSettings, ServerFnError> {
    use crate::server::{auth, db, extensions};
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    extensions::update_admin_settings(
        &mut conn,
        &id,
        &digest,
        revision,
        schema_version.unwrap_or(1),
        value,
    )
    .await
}
