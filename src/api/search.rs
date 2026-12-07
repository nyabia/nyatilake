use crate::models::{
    account::Account,
    search::{SearchKind, SearchResults},
};
use dioxus::prelude::*;

#[get("/api/mentions/suggestions?query")]
pub async fn suggest_mention_accounts(query: String) -> Result<Vec<Account>, ServerFnError> {
    crate::server::search::suggest_mentions(query).await
}

#[get("/api/search?q&kind&before")]
pub async fn search(
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    crate::server::search::find(q, kind, before).await
}
