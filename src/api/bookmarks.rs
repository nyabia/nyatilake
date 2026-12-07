use crate::models::{
    bookmark_folders::{BookmarkEdit, BookmarkFolder},
    feed::FeedPage,
};
use dioxus::prelude::*;

#[get("/api/bookmarks?before")]
pub async fn bookmarks(before: Option<String>) -> Result<FeedPage, ServerFnError> {
    crate::server::bookmarks::list(before).await
}

#[post("/api/bookmarks")]
pub async fn set_bookmark(note_id: String, bookmarked: bool) -> Result<bool, ServerFnError> {
    crate::server::bookmarks::set(note_id, bookmarked).await
}

#[get("/api/bookmarks/folders?expected_account_id&note_id")]
pub async fn folders(
    expected_account_id: String,
    note_id: Option<String>,
) -> Result<Vec<BookmarkFolder>, ServerFnError> {
    crate::server::bookmarks::folders(expected_account_id, note_id).await
}

#[get("/api/bookmarks/page?expected_account_id&folder_id&before")]
pub async fn page(
    expected_account_id: String,
    folder_id: Option<String>,
    before: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::bookmarks::page(expected_account_id, folder_id, before).await
}

#[post("/api/bookmarks/edit")]
pub async fn change(
    expected_account_id: String,
    edit: BookmarkEdit,
) -> Result<Option<String>, ServerFnError> {
    crate::server::bookmarks::edit(expected_account_id, edit).await
}
