use crate::models::emoji::{
    EmojiAdminPage, EmojiCategoryCount, EmojiImport, EmojiMetadata, EmojiMetadataUpdate, EmojiPage,
    EmojiPickerGroup, RemoteEmojiPage,
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation, Public};
use dioxus::prelude::*;

#[get("/api/emojis?after&q", _: Public)]
pub async fn local_emojis(
    after: Option<String>,
    q: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::list(after, q).await
}

#[get("/api/emojis/groups", _: Public)]
pub async fn local_emoji_groups() -> Result<Vec<EmojiPickerGroup>, ServerFnError> {
    crate::server::emojis::picker_groups().await
}

#[get("/api/emojis/group?category&after", _: Public)]
pub async fn local_emoji_group(
    category: Option<String>,
    after: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::picker_group(category, after).await
}

#[get("/api/emojis/matches?names", _: Public)]
pub async fn emoji_matches(names: String) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::find_matches(names).await
}

#[get("/api/admin/emojis?after&q&category&uncategorized", admin: Admin)]
pub async fn admin_emojis(
    after: Option<String>,
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<EmojiAdminPage, ServerFnError> {
    crate::server::emojis::admin_list(admin, after, q, category, uncategorized.unwrap_or(false))
        .await
}

#[get("/api/admin/emojis/category-counts", admin: Admin)]
pub async fn admin_emoji_category_counts() -> Result<Vec<EmojiCategoryCount>, ServerFnError> {
    crate::server::emojis::category_counts(admin).await
}

#[get("/api/admin/emojis/category-members?q&category&uncategorized", admin: Admin)]
pub async fn admin_emoji_category_members(
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::category_members(admin, q, category, uncategorized.unwrap_or(false))
        .await
}

#[post("/api/admin/emojis/batch-category", admin: AdminMutation)]
pub async fn update_emoji_categories(
    names: Vec<String>,
    category: Option<String>,
) -> Result<usize, ServerFnError> {
    crate::server::emojis::update_categories(admin, names, category).await
}

#[get("/api/admin/emojis/known-remote?q&before", admin: Admin)]
pub async fn known_remote_emojis(
    q: Option<String>,
    before: Option<String>,
) -> Result<RemoteEmojiPage, ServerFnError> {
    crate::server::emojis::known_remote::list(admin, q, before).await
}

#[get("/api/admin/emojis/known-remote/detail?host&name", admin: Admin)]
pub async fn known_remote_emoji(host: String, name: String) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::known_remote::detail(admin, host, name).await
}

#[post("/api/admin/emojis/known-remote/import", admin: AdminMutation)]
pub async fn import_known_emoji(
    host: String,
    name: String,
    input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::known_remote::import(admin, host, name, input).await
}

#[post("/api/admin/emojis/remote-detail", admin: AdminMutation)]
pub async fn remote_emoji_detail(
    origin: String,
    name: String,
) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::from_misskey(admin, origin, name).await
}

#[post("/api/admin/emojis/import", admin: AdminMutation)]
pub async fn import_emoji(input: EmojiImport) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::import(admin, input).await
}

#[get("/api/admin/emojis/{name}/metadata", admin: Admin)]
pub async fn emoji_metadata(name: String) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::admin_metadata(admin, name).await
}

#[post("/api/admin/emojis/{name}/metadata", admin: AdminMutation)]
pub async fn update_emoji_metadata(
    name: String,
    input: EmojiMetadataUpdate,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::update_metadata(admin, name, input).await
}
