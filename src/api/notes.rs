use crate::models::{
    compose::{CreateNote, QuoteComposerSettings, RedraftSeed},
    feed::FeedPage,
    note::{Note, NoteRevisions, NoteThread, ReactionParticipantPage, Visibility},
};
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation, OptionalViewer};
use dioxus::prelude::*;

#[post("/api/notes/lookup", member: Member)]
pub async fn lookup_notes(ids: Vec<String>) -> Result<Vec<Note>, ServerFnError> {
    crate::server::posts::thread::lookup_notes_as(ids, Some(&member.user().id)).await
}

#[get("/api/notes/{id}?expanded", viewer: OptionalViewer)]
pub async fn note_thread(id: String, expanded: Option<bool>) -> Result<NoteThread, ServerFnError> {
    crate::server::posts::thread::thread_as(id, viewer.id(), expanded.unwrap_or_default()).await
}

#[get("/api/notes/{id}/replies?before&expanded", viewer: OptionalViewer)]
pub async fn note_replies(
    id: String,
    before: Option<String>,
    expanded: Option<bool>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::posts::thread::replies(id, before, viewer.id(), expanded.unwrap_or_default())
        .await
}

#[post("/api/notes", member: MemberMutation)]
pub async fn create_note(
    input: CreateNote,
    expected_account_id: Option<String>,
) -> Result<Note, ServerFnError> {
    crate::server::posts::commands::create(
        member.into_user(),
        input,
        expected_account_id.as_deref(),
    )
    .await
}

#[get("/api/settings/quote-composer", member: Member)]
pub async fn quote_composer_settings() -> Result<QuoteComposerSettings, ServerFnError> {
    crate::server::posts::commands::quote_composer_settings(&member.user().id).await
}

#[post("/api/settings/quote-composer/dismiss-notice", member: MemberMutation)]
pub async fn dismiss_quote_notice() -> Result<(), ServerFnError> {
    crate::server::posts::commands::dismiss_quote_notice(&member.user().id).await
}

#[get("/api/notes/{original_id}/redraft", member: Member)]
pub async fn redraft_seed(original_id: String) -> Result<RedraftSeed, ServerFnError> {
    crate::server::posts::redraft::seed(member.user(), original_id).await
}

#[post("/api/notes/redraft/delete-original", member: MemberMutation)]
pub async fn delete_redraft_original(
    original_id: String,
    request_id: String,
    expected_account_id: Option<String>,
) -> Result<(), ServerFnError> {
    crate::server::posts::redraft::delete_original(
        member.user(),
        original_id,
        request_id,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/notes/redraft", member: MemberMutation)]
pub async fn publish_redraft(
    original_id: String,
    input: CreateNote,
    original_deleted: bool,
    expected_account_id: Option<String>,
) -> Result<Note, ServerFnError> {
    crate::server::posts::redraft::publish(
        member.into_user(),
        original_id,
        input,
        original_deleted,
        expected_account_id.as_deref(),
    )
    .await
}

#[get("/api/notes/{id}/history?before", viewer: OptionalViewer)]
pub async fn note_revisions(
    id: String,
    before: Option<i32>,
) -> Result<NoteRevisions, ServerFnError> {
    crate::server::posts::revisions::history(id, before, viewer.id()).await
}

#[post("/api/notes/{id}/edit", member: MemberMutation)]
pub async fn edit_note(
    id: String,
    expected_revision: i32,
    body: String,
    cw: Option<String>,
    allow_quotes: Option<bool>,
) -> Result<(), ServerFnError> {
    crate::server::posts::revisions::edit(
        member.user(),
        id,
        expected_revision,
        body,
        cw,
        allow_quotes,
    )
    .await
}

#[post("/api/polls/vote", member: MemberMutation)]
pub async fn vote_poll(note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    crate::server::posts::commands::vote(&member.user().id, note_id, choice).await
}

#[post("/api/renotes", member: MemberMutation)]
pub async fn renote(
    note_id: String,
    visibility: Visibility,
    request_id: String,
    replace_id: Option<String>,
) -> Result<String, ServerFnError> {
    crate::server::posts::renotes::renote(
        member.user(),
        note_id,
        visibility,
        request_id,
        replace_id,
    )
    .await
}

#[post("/api/notes/delete", member: MemberMutation)]
pub async fn delete_note(id: String) -> Result<(), ServerFnError> {
    crate::server::posts::publication::delete_as(id, member.into_user()).await
}

#[post("/api/reactions", member: MemberMutation)]
pub async fn set_reaction(note_id: String, emoji: Option<String>) -> Result<Note, ServerFnError> {
    crate::server::posts::reactions::react_as(note_id, emoji, member.into_user()).await
}

#[get("/api/notes/{note_id}/reaction-participants?emoji&before", viewer: OptionalViewer)]
pub async fn reaction_participants(
    note_id: String,
    emoji: String,
    before: Option<String>,
) -> Result<ReactionParticipantPage, ServerFnError> {
    crate::server::posts::reaction_participants::list(note_id, emoji, before, viewer.id()).await
}
