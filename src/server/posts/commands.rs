use super::{
    hydration::hydrate,
    publication::{self, create_as},
};
use crate::models::{
    compose::{CreateNote, QuoteComposerSettings},
    note::Note,
};
use crate::server::{
    accounts::UserRow,
    auth,
    db::{self, TransactionError},
    note_access::visible_row,
    polls,
};
use diesel_async::AsyncConnection;
use dioxus::prelude::ServerFnError;

pub async fn create(
    user: UserRow,
    input: CreateNote,
    expected_account_id: Option<&str>,
) -> Result<Note, ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    create_as(input, user).await
}

pub(crate) async fn quote_composer_settings(
    account_id: &str,
) -> Result<QuoteComposerSettings, ServerFnError> {
    let mut conn = db::connection().await?;
    publication::quote_composer_settings(&mut conn, account_id)
        .await
        .map_err(db::internal)
}

pub(crate) async fn dismiss_quote_notice(account_id: &str) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    publication::dismiss_quote_notice(&mut conn, account_id)
        .await
        .map_err(db::internal)
}

pub async fn vote(account_id: &str, note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async |conn| {
            polls::vote(conn, &note_id, account_id, polls::Choice::Index(choice)).await?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)?;
    let note = visible_row(&mut conn, Some(account_id), &note_id).await?;
    hydrate(&mut conn, vec![note], Some(account_id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "투표를 찾을 수 없습니다."))
}
