use crate::models::site::{PolicyKind, ServerRules, SiteInfo, SiteSettings, SiteSettingsGroup};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation, Public};
use dioxus::prelude::*;

#[get("/api/site", _: Public)]
pub async fn site_info() -> Result<SiteInfo, ServerFnError> {
    crate::server::site::info().await
}

#[get("/api/site/rules", _: Public)]
pub async fn server_rules() -> Result<ServerRules, ServerFnError> {
    crate::server::site::server_rules().await
}

#[get("/api/site/policy?kind", _: Public)]
pub async fn policy(kind: PolicyKind) -> Result<Option<String>, ServerFnError> {
    crate::server::site::policy(kind).await
}

#[get("/api/admin/site", admin: Admin)]
pub async fn site_settings() -> Result<SiteSettings, ServerFnError> {
    crate::server::site::settings(admin).await
}

#[post("/api/admin/site", admin: AdminMutation)]
pub async fn update_site_settings(
    input: SiteSettings,
    group: Option<SiteSettingsGroup>,
) -> Result<SiteSettings, ServerFnError> {
    crate::server::site::update(admin, input, group).await
}

#[post("/api/admin/site/icon/reset", admin: AdminMutation)]
pub async fn reset_site_icon() -> Result<SiteInfo, ServerFnError> {
    crate::server::site_icon::reset(admin).await
}
