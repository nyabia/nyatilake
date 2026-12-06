use super::{hydration::hydrate, publication::{self, create_as, delete_as}};
use crate::models::{compose::{CreateNote, QuoteComposerSettings}, note::Note};
use crate::server::{auth, db::{self, TransactionError}, note_access::visible_row, polls};
use diesel_async::AsyncConnection;
use dioxus::prelude::ServerFnError;

pub async fn create(input: CreateNote, expected_account_id: Option<&str>) -> Result<Note, ServerFnError> {
    create_as(input, auth::mutation_user_for(expected_account_id).await?).await
}

pub(crate) async fn quote_composer_settings() -> Result<QuoteComposerSettings, ServerFnError> {
    let user = auth::require_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    publication::quote_composer_settings(&mut conn, &user.id).await.map_err(db::internal)
}

pub(crate) async fn dismiss_quote_notice() -> Result<(), ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    publication::dismiss_quote_notice(&mut conn, &user.id).await.map_err(db::internal)
}

pub async fn delete(id: String) -> Result<(), ServerFnError> {
    delete_as(id, auth::mutation_user().await?).await
}

pub async fn vote(note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async |conn| {
            polls::vote(
                conn,
                &note_id,
                &user.id,
                polls::Choice::Index(choice),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)?;
    let note = visible_row(&mut conn, Some(&user.id), &note_id).await?;
    hydrate(&mut conn, vec![note], Some(&user.id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "투표를 찾을 수 없습니다."))
}
