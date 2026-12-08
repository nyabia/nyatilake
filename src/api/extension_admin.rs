#[cfg(feature = "server")]
use crate::contracts::extension_admin::AdminSettings;
use crate::contracts::extension_admin::Package;
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation};
use dioxus::prelude::*;

#[get("/api/admin/extensions", _: Admin)]
pub async fn list() -> Result<Vec<Package>, ServerFnError> {
    use crate::server::{db, extensions};
    let mut conn = db::connection().await?;
    extensions::list_installed(&mut conn).await
}

#[post("/api/admin/extensions/state", _: AdminMutation)]
pub async fn set_enabled(id: String, digest: String, enabled: bool) -> Result<(), ServerFnError> {
    use crate::server::{db, extensions};
    let mut conn = db::connection().await?;
    extensions::set_enabled(&mut conn, &id, &digest, enabled).await
}

#[cfg(feature = "server")]
#[get("/api/admin/addins/{id}/settings?digest", _: Admin)]
pub async fn settings(id: String, digest: String) -> Result<AdminSettings, ServerFnError> {
    use crate::server::{db, extensions};
    let mut conn = db::connection().await?;
    extensions::get_admin_settings(&mut conn, &id, &digest).await
}

#[cfg(feature = "server")]
#[post("/api/admin/addins/{id}/settings?digest", _: AdminMutation)]
pub async fn update_settings(
    id: String,
    digest: String,
    revision: i64,
    schema_version: Option<i32>,
    value: serde_json::Value,
) -> Result<AdminSettings, ServerFnError> {
    use crate::server::{db, extensions};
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
