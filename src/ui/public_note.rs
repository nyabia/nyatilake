use super::{
    feed::{reaction_people_id, NoteMenu, ReactionPeople},
    i18n::{view_reply_count, Message},
    shared::{
        available_renote_target, use_note_snapshots, ContentWarning, NoteBody, NoteHeading,
        NotePollView, RenoteAttribution, ReplyParentContext, SharedNote, UnavailableRenote,
    },
    Route,
};
use crate::models::{account::Account, note::Note};
use dioxus::prelude::*;
use lucide_dioxus::MessageCircle;

#[component]
pub fn PublicNoteCard(
    note: Note,
    #[props(default = false)] expanded: bool,
    #[props(default)] thread_card: bool,
) -> Element {
    let state = use_context::<super::AppState>();
    let signed_in = (state.account)().is_some();
    let guest = (!signed_in).then_some(&note);
    use_note_snapshots([
        guest.map(|note| note.id.as_str()),
        guest
            .and_then(|note| note.renote_target.as_deref())
            .map(|original| original.id.as_str()),
    ]);
    if signed_in {
        return rsx! { super::feed::NoteCard { note, expanded, thread_card } };
    }
    if state.deleted_notes.read().contains(&note.id) {
        return rsx! { div { class: "deleted-note", "삭제된 글입니다." } };
    }
    if !note.pure_renote {
        return rsx! { GuestNoteCard { key: "{note.id}", note, expanded, thread_card } };
    }
    let Some(original) = available_renote_target(&note, state).cloned() else {
        return rsx! { UnavailableRenote { actor: note.author } };
    };
    rsx! { GuestNoteCard { key: "{original.id}", note: original, expanded, renote_actor: note.author, thread_card } }
}

#[component]
fn GuestNoteCard(
    note: Note,
    expanded: bool,
    renote_actor: Option<Account>,
    thread_card: bool,
) -> Element {
    let reveal = use_signal(|| expanded);
    let interactive = (use_context::<super::AppState>().interactive)();
    let people = reaction_people_id(&note);
    rsx! {
        article { class: "note-card", "data-note-id": "{note.id}",
            if let Some(actor) = renote_actor { RenoteAttribution { actor } }
            if !thread_card {
                if let Some(parent) = &note.reply_parent { ReplyParentContext { note: parent.clone() } }
            }
            NoteHeading { id: note.id.clone(), author: note.author.clone(), public_id: note.public_id.clone(), created_at: note.created_at.clone(), edited: note.edited, visibility: note.visibility, source_url: note.source_url.clone(), site: note.source_site.clone(), detailed: expanded }
            if let Some(cw) = &note.cw {
                ContentWarning { title: cw.clone(), revealed: reveal }
            }
            if note.cw.is_none() || reveal() {
                if let Some(title) = &note.title { strong { "{title}" } }
                if !note.text.is_empty() || note.html.is_some() {
                    NoteBody {
                        text: note.text.clone(), is_mfm: note.is_mfm, body_emojis: note.body_emojis.clone(),
                        html_emojis: note.html_emojis.clone(), note_id: note.id.clone(), remote: note.author.host.is_some(),
                        html: note.html.clone(), embeds: true, author_host: note.author.host.clone(),
                        fold_tall: !expanded,
                        link_card: note.link_card.clone(),
                        mfm_mention_urls: note.mfm_mention_urls.clone(),
                        mention_media: note.mention_media.clone(),
                        extension_properties: note.author.extension_properties.clone(),
                    }
                }
                if let Some(poll) = &note.poll { PublicPoll { key: "{note.id}", note_id:note.id.clone(), remote: note.author.host.is_some(), poll: poll.clone() } }
                if note.text.is_empty() && note.html.is_none() && note.title.is_none() && note.poll.is_none() && !note.has_renote && note.attachments.is_empty() {
                    span { "본문이 없는 글" }
                }
                if note.has_renote { SharedNote { preview: note.renote.clone() } }
                if !note.attachments.is_empty() {
                    super::shared::NoteAttachments { attachments: note.attachments.clone() }
                }
            }
            if let Some(id) = &people {
                ReactionPeople { id: id.clone(), note_id: note.id.clone(), reactions: note.reactions.clone(), interactive }
            }
            div { class: "note-actions",
                Link { to: Route::NotePage { id: note.public_id.clone() }, class: "note-action note-reply-view",
                    title: Message::NoteActionViewReplies.text(), aria_label: view_reply_count(note.reply_count),
                    MessageCircle {} span { "{note.reply_count}" }
                }
                div { class: "note-secondary-actions",
                    NoteMenu { note_id: note.id.clone(), public_id: note.public_id.clone(), source_url: note.source_url.clone(), interactive,
                        remote_author: note.author.host.is_some(), visibility: note.visibility,
                        reaction_people: people, owned_note: None }
                }
            }
        }
    }
}

#[component]
fn PublicPoll(note_id: String, remote: bool, poll: crate::models::note::NotePoll) -> Element {
    super::shared::use_visible_note(use_context::<super::AppState>(), note_id.clone());
    rsx! {NotePollView{note_id,remote,poll}}
}
