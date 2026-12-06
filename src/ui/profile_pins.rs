use super::{i18n::Message, public_note::PublicNoteCard};
use crate::models::note::Note;
use dioxus::prelude::*;

#[component]
pub(super) fn PinnedNotes(notes: Vec<Note>) -> Element {
    if notes.is_empty() {
        return rsx! {};
    }
    let heading = Message::ProfilePinnedNotes.text();
    rsx! {
        section { aria_label: &heading,
            h2 { class: "detail-section-heading", "{heading}" }
            div { class: "public-notes",
                for note in notes {
                    PublicNoteCard { key: "{note.id}", note }
                }
            }
        }
    }
}
