use crate::models::site::{PolicyKind, ServerRules, SiteInfo, SiteSettings, SiteSettingsGroup};
use dioxus::prelude::*;

#[get("/api/site")]
pub async fn site_info() -> Result<SiteInfo, ServerFnError> {
    crate::server::site::info().await
}

#[get("/api/site/rules")]
pub async fn server_rules() -> Result<ServerRules, ServerFnError> {
    crate::server::site::server_rules().await
}

#[get("/api/site/policy?kind")]
pub async fn policy(kind: PolicyKind) -> Result<Option<String>, ServerFnError> {
    crate::server::site::policy(kind).await
}

#[get("/api/admin/site")]
pub async fn site_settings() -> Result<SiteSettings, ServerFnError> {
    crate::server::site::settings().await
}

#[post("/api/admin/site")]
pub async fn update_site_settings(
    input: SiteSettings,
    group: Option<SiteSettingsGroup>,
) -> Result<SiteSettings, ServerFnError> {
    crate::server::site::update(input, group).await
}

#[post("/api/admin/site/icon/reset")]
pub async fn reset_site_icon() -> Result<SiteInfo, ServerFnError> {
    crate::server::site_icon::reset().await
}
