use crate::models::emoji::{
    EmojiAdminPage, EmojiCategoryCount, EmojiImport, EmojiMetadata, EmojiMetadataUpdate, EmojiPage,
    EmojiPickerGroup, RemoteEmojiPage,
};
use dioxus::prelude::*;

#[get("/api/emojis?after&q")]
pub async fn local_emojis(
    after: Option<String>,
    q: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::list(after, q).await
}

#[get("/api/emojis/groups")]
pub async fn local_emoji_groups() -> Result<Vec<EmojiPickerGroup>, ServerFnError> {
    crate::server::emojis::picker_groups().await
}

#[get("/api/emojis/group?category&after")]
pub async fn local_emoji_group(
    category: Option<String>,
    after: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::picker_group(category, after).await
}

#[get("/api/emojis/matches?names")]
pub async fn emoji_matches(names: String) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::find_matches(names).await
}

#[get("/api/admin/emojis?after&q&category&uncategorized")]
pub async fn admin_emojis(
    after: Option<String>,
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<EmojiAdminPage, ServerFnError> {
    crate::server::emojis::admin_list(after, q, category, uncategorized.unwrap_or(false)).await
}

#[get("/api/admin/emojis/category-counts")]
pub async fn admin_emoji_category_counts() -> Result<Vec<EmojiCategoryCount>, ServerFnError> {
    crate::server::emojis::category_counts().await
}

#[get("/api/admin/emojis/category-members?q&category&uncategorized")]
pub async fn admin_emoji_category_members(
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::category_members(q, category, uncategorized.unwrap_or(false)).await
}

#[post("/api/admin/emojis/batch-category")]
pub async fn update_emoji_categories(
    names: Vec<String>,
    category: Option<String>,
) -> Result<usize, ServerFnError> {
    crate::server::emojis::update_categories(names, category).await
}

#[get("/api/admin/emojis/known-remote?q&before")]
pub async fn known_remote_emojis(
    q: Option<String>,
    before: Option<String>,
) -> Result<RemoteEmojiPage, ServerFnError> {
    crate::server::emojis::known_remote::list(q, before).await
}

#[get("/api/admin/emojis/known-remote/detail?host&name")]
pub async fn known_remote_emoji(host: String, name: String) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::known_remote::detail(host, name).await
}

#[post("/api/admin/emojis/known-remote/import")]
pub async fn import_known_emoji(
    host: String,
    name: String,
    input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::known_remote::import(host, name, input).await
}

#[post("/api/admin/emojis/remote-detail")]
pub async fn remote_emoji_detail(
    origin: String,
    name: String,
) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::from_misskey(origin, name).await
}

#[post("/api/admin/emojis/import")]
pub async fn import_emoji(input: EmojiImport) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::import(input).await
}

#[get("/api/admin/emojis/{name}/metadata")]
pub async fn emoji_metadata(name: String) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::admin_metadata(name).await
}

#[post("/api/admin/emojis/{name}/metadata")]
pub async fn update_emoji_metadata(
    name: String,
    input: EmojiMetadataUpdate,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::update_metadata(name, input).await
}
