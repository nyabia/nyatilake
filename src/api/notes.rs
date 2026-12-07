use crate::models::{
    compose::{CreateNote, QuoteComposerSettings, RedraftSeed},
    feed::FeedPage,
    note::{Note, NoteRevisions, NoteThread, ReactionParticipantPage, Visibility},
};
use dioxus::prelude::*;

#[post("/api/notes/lookup")]
pub async fn lookup_notes(ids: Vec<String>) -> Result<Vec<Note>, ServerFnError> {
    crate::server::posts::thread::lookup_notes(ids).await
}

#[get("/api/notes/{id}")]
pub async fn note_thread(id: String) -> Result<NoteThread, ServerFnError> {
    crate::server::posts::thread::thread(id).await
}

#[get("/api/notes/{id}/replies?before")]
pub async fn note_replies(id: String, before: Option<String>) -> Result<FeedPage, ServerFnError> {
    crate::server::posts::thread::replies(id, before).await
}

#[post("/api/notes")]
pub async fn create_note(
    input: CreateNote,
    expected_account_id: Option<String>,
) -> Result<Note, ServerFnError> {
    crate::server::posts::commands::create(input, expected_account_id.as_deref()).await
}

#[get("/api/settings/quote-composer")]
pub async fn quote_composer_settings() -> Result<QuoteComposerSettings, ServerFnError> {
    crate::server::posts::commands::quote_composer_settings().await
}

#[post("/api/settings/quote-composer/dismiss-notice")]
pub async fn dismiss_quote_notice() -> Result<(), ServerFnError> {
    crate::server::posts::commands::dismiss_quote_notice().await
}

#[get("/api/notes/{original_id}/redraft")]
pub async fn redraft_seed(original_id: String) -> Result<RedraftSeed, ServerFnError> {
    crate::server::posts::redraft::seed(original_id).await
}

#[post("/api/notes/redraft/delete-original")]
pub async fn delete_redraft_original(
    original_id: String,
    request_id: String,
    expected_account_id: Option<String>,
) -> Result<(), ServerFnError> {
    crate::server::posts::redraft::delete_original(
        original_id,
        request_id,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/notes/redraft")]
pub async fn publish_redraft(
    original_id: String,
    input: CreateNote,
    original_deleted: bool,
    expected_account_id: Option<String>,
) -> Result<Note, ServerFnError> {
    crate::server::posts::redraft::publish(
        original_id,
        input,
        original_deleted,
        expected_account_id.as_deref(),
    )
    .await
}

#[get("/api/notes/{id}/history?before")]
pub async fn note_revisions(
    id: String,
    before: Option<i32>,
) -> Result<NoteRevisions, ServerFnError> {
    crate::server::posts::revisions::history(id, before).await
}

#[post("/api/notes/{id}/edit")]
pub async fn edit_note(
    id: String,
    expected_revision: i32,
    body: String,
    cw: Option<String>,
    allow_quotes: Option<bool>,
) -> Result<(), ServerFnError> {
    crate::server::posts::revisions::edit(id, expected_revision, body, cw, allow_quotes).await
}

#[post("/api/polls/vote")]
pub async fn vote_poll(note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    crate::server::posts::commands::vote(note_id, choice).await
}

#[post("/api/renotes")]
pub async fn renote(
    note_id: String,
    visibility: Visibility,
    request_id: String,
    replace_id: Option<String>,
) -> Result<String, ServerFnError> {
    crate::server::posts::renotes::renote(note_id, visibility, request_id, replace_id).await
}

#[post("/api/notes/delete")]
pub async fn delete_note(id: String) -> Result<(), ServerFnError> {
    crate::server::posts::commands::delete(id).await
}

#[post("/api/reactions")]
pub async fn set_reaction(note_id: String, emoji: Option<String>) -> Result<Note, ServerFnError> {
    crate::server::posts::reactions::react(note_id, emoji).await
}

#[get("/api/notes/{note_id}/reaction-participants?emoji&before")]
pub async fn reaction_participants(
    note_id: String,
    emoji: String,
    before: Option<String>,
) -> Result<ReactionParticipantPage, ServerFnError> {
    crate::server::posts::reaction_participants::list(note_id, emoji, before).await
}
