#![expect(
    clippy::too_many_arguments,
    reason = "Dioxus generates sibling handlers with one argument per emoji upload query field plus the file stream"
)]

use crate::models::{note::Attachment, site::SiteInfo};
#[cfg(feature = "server")]
use crate::server::auth::request::{AdminMutation, MemberMutation};
use dioxus::fullstack::FileStream;
use dioxus::prelude::*;

/// Machine-readable `ServerFnError::ServerError.details` for note attachments.
/// Other media endpoints need not implement this contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UploadRejection {
    FileTooLarge,
    QuotaFull,
    UnsupportedMedia,
}

#[post("/api/media/upload?high_quality&expected_account_id", member: MemberMutation)]
pub async fn upload_media(
    high_quality: Option<bool>,
    expected_account_id: Option<String>,
    file: FileStream,
) -> Result<Attachment, ServerFnError> {
    crate::server::media::upload(
        member.user(),
        file,
        high_quality.unwrap_or(false),
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/admin/site/icon", admin: AdminMutation)]
pub async fn upload_site_icon(file: FileStream) -> Result<SiteInfo, ServerFnError> {
    crate::server::site_icon::upload(admin, file).await
}

#[post("/api/admin/emojis/{name}?category&aliases&license&sensitive&local_only&allowed_roles", admin: AdminMutation)]
pub async fn register_emoji(
    name: String,
    category: Option<String>,
    aliases: Option<String>,
    license: Option<String>,
    sensitive: Option<bool>,
    local_only: Option<bool>,
    allowed_roles: Option<String>,
    file: FileStream,
) -> Result<(), ServerFnError> {
    crate::server::emojis::upload(
        admin,
        name,
        category,
        aliases,
        license,
        sensitive,
        local_only,
        allowed_roles,
        file,
    )
    .await
}
