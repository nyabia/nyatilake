use crate::models::feed::{FeedKind, FeedPage};
use dioxus::prelude::*;

#[get("/api/public-preview")]
pub async fn public_preview() -> Result<FeedPage, ServerFnError> {
    crate::server::feeds::public_preview().await
}

#[get("/api/feed?kind&before&ceiling")]
pub async fn feed(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::feeds::feed(kind, before, ceiling).await
}
