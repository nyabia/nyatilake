use crate::models::feed::{FeedKind, FeedPage};
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, Public};
use dioxus::prelude::*;

#[get("/api/public-preview", _: Public)]
pub async fn public_preview() -> Result<FeedPage, ServerFnError> {
    crate::server::feeds::public_preview().await
}

#[get("/api/feed?kind&before&ceiling", member: Member)]
pub async fn feed(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::feeds::feed_as(kind, before, ceiling, member.into_user()).await
}
