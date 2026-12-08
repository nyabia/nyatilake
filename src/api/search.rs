use crate::models::search::{MentionSuggestion, SearchKind, SearchResults};
#[cfg(feature = "server")]
use crate::server::auth::request::Member;
use dioxus::prelude::*;

#[get("/api/mentions/suggestions?query", member: Member)]
pub async fn suggest_mention_accounts(
    query: String,
) -> Result<Vec<MentionSuggestion>, ServerFnError> {
    crate::server::search::suggest_mentions(&member.user().id, query).await
}

#[get("/api/search?q&kind&before", member: Member)]
pub async fn search(
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    crate::server::search::find(&member.user().id, q, kind, before).await
}
