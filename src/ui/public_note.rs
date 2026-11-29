use super::{
    shared::{
        available_renote_target, ContentWarning, NoteBody, NoteHeading, NotePollView,
        ReactionLabel, RenoteAttribution, SharedNote, UnavailableRenote,
    },
    Route,
};
use crate::models::{note_path_id, Account, Note};
use dioxus::prelude::*;
use lucide_dioxus::{CornerDownRight, MessageCircle};

#[component]
pub fn PublicNoteCard(note: Note, #[props(default = false)] expanded: bool) -> Element {
    let state = use_context::<super::AppState>();
    if (state.account)().is_some() {
        return rsx! { super::feed::NoteCard { note, expanded } };
    }
    if state.deleted_notes.read().contains(&note.id) {
        return rsx! { div { class: "deleted-note", "삭제된 글입니다." } };
    }
    if !note.pure_renote {
        return rsx! { GuestNoteCard { key: "{note.id}", note, expanded } };
    }
    let Some(original) = available_renote_target(&note, state).cloned() else {
        return rsx! { UnavailableRenote { actor: note.author } };
    };
    rsx! { GuestNoteCard { key: "{original.id}", note: original, expanded, renote_actor: note.author } }
}

#[component]
fn GuestNoteCard(note: Note, expanded: bool, renote_actor: Option<Account>) -> Element {
    let reveal = use_signal(|| expanded);
    let interactive = (use_context::<super::AppState>().interactive)();
    rsx! {
        article { class: "note-card", "data-note-id": "{note.id}",
            if let Some(actor) = renote_actor { RenoteAttribution { actor } }
            if let Some(parent) = &note.reply_to {
                Link { to: Route::NotePage { id: note_path_id(parent) }, class: "reply-context", CornerDownRight {} "답글" }
            }
            NoteHeading { id: note.id.clone(), author: note.author.clone(), public_id: note.public_id.clone(), created_at: note.created_at.clone(), visibility: note.visibility, source_url: note.source_url.clone(), site: note.source_site.clone(), detailed: expanded }
            if let Some(cw) = &note.cw {
                ContentWarning { title: cw.clone(), revealed: reveal }
            }
            if note.cw.is_none() || reveal() {
                if let Some(title) = &note.title { strong { "{title}" } }
                if !note.text.is_empty() || note.html.is_some() {
                    NoteBody {
                        text: note.text.clone(), is_mfm: note.is_mfm, body_emojis: note.body_emojis.clone(),
                        html_emojis: note.html_emojis.clone(), remote_emoji_note_id: note.author.host.as_ref().map(|_| note.id.clone()),
                        html: note.html.clone(), embeds: true, author_host: note.author.host.clone(),
                        mfm_mention_urls: note.mfm_mention_urls.clone(),
                        mention_icons: note.mention_icons.clone(),
                        extension_properties: note.author.extension_properties.clone(),
                    }
                }
                if let Some(poll) = &note.poll { PublicPoll { key: "{note.id}", note_id:note.id.clone(), remote: note.author.host.is_some(), poll: poll.clone() } }
                if note.text.is_empty() && note.html.is_none() && note.title.is_none() && note.poll.is_none() && !note.has_renote && note.attachments.is_empty() {
                    span { "본문이 없는 글" }
                }
                if note.has_renote { SharedNote { preview: note.renote.clone() } }
                if !note.attachments.is_empty() {
                    div { class: "note-attachments", "data-count": note.attachments.len(),
                        for attachment in &note.attachments {
                            super::shared::NoteAttachment { key: "{attachment.id}", attachment: attachment.clone(), }
                        }
                    }
                }
            }
            if !note.reactions.is_empty() {
                div { class: "reaction-list", role: "list", aria_label: "리액션",
                    for reaction in &note.reactions {
                        span { class: "reaction", role: "listitem", key: "{reaction.emoji}", aria_label: "{reaction.emoji} {reaction.count}개",
                            ReactionLabel { emoji: reaction.emoji.clone(), icon_url: reaction.icon_url.clone() }
                            small { "{reaction.count}" }
                        }
                    }
                }
            }
            div { class: "note-actions",
                Link { to: Route::NotePage { id: note.public_id.clone() }, class: "note-action", title: "답글 보기", aria_label: "답글 {note.reply_count}개 보기", MessageCircle {} span { "{note.reply_count}" } }
                div { class: "note-secondary-actions",
                    super::feed::NoteMenu { note_id: note.id.clone(), public_id: note.public_id.clone(), source_url: note.source_url.clone(), interactive,
                        on_redraft: None, redraft_note: None }
                }
            }
        }
    }
}

#[component]
fn PublicPoll(note_id: String, remote: bool, poll: crate::models::NotePoll) -> Element {
    super::shared::use_visible_note(use_context::<super::AppState>(), note_id.clone());
    rsx! {NotePollView{note_id,remote,poll}}
}
