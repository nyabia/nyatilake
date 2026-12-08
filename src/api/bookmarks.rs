use crate::models::{
    bookmark_folders::{BookmarkEdit, BookmarkFolder},
    feed::FeedPage,
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use dioxus::prelude::*;

#[get("/api/bookmarks?before", member: Member)]
pub async fn bookmarks(before: Option<String>) -> Result<FeedPage, ServerFnError> {
    crate::server::bookmarks::list(&member.user().id, before).await
}

#[post("/api/bookmarks", member: MemberMutation)]
pub async fn set_bookmark(note_id: String, bookmarked: bool) -> Result<bool, ServerFnError> {
    crate::server::bookmarks::set(&member.user().id, note_id, bookmarked).await
}

#[get("/api/bookmarks/folders?expected_account_id&note_id", member: Member)]
pub async fn folders(
    expected_account_id: String,
    note_id: Option<String>,
) -> Result<Vec<BookmarkFolder>, ServerFnError> {
    crate::server::bookmarks::folders(&member.user().id, expected_account_id, note_id).await
}

#[get("/api/bookmarks/page?expected_account_id&folder_id&before", member: Member)]
pub async fn page(
    expected_account_id: String,
    folder_id: Option<String>,
    before: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::bookmarks::page(&member.user().id, expected_account_id, folder_id, before).await
}

#[post("/api/bookmarks/edit", member: MemberMutation)]
pub async fn change(
    expected_account_id: String,
    edit: BookmarkEdit,
) -> Result<Option<String>, ServerFnError> {
    crate::server::bookmarks::edit(&member.user().id, expected_account_id, edit).await
}
