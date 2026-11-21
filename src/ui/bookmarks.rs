use super::{
    feed::NoteCard,
    i18n::Message,
    shared::{EmptyState, ErrorNotice, Loading, SignInPrompt},
    AppState,
};
use crate::api;
use dioxus::prelude::*;

#[component]
pub(super) fn SavedNotes() -> Element {
    let state = use_context::<AppState>();
    let title = Message::Bookmarks.text();
    rsx! {
        document::Title { "{title} · NyatiLake" }
        if (state.account)().is_some() { SavedPage {} } else { SignInPrompt {} }
    }
}

#[component]
fn SavedPage() -> Element {
    let state = use_context::<AppState>();
    let mut cursors = use_signal(Vec::<String>::new);
    let mut page = use_resource(move || {
        let _revision = (state.bookmark_revision)();
        let before = cursors.read().last().cloned();
        api::bookmarks(before)
    });
    let result = page.read();
    rsx! {
        section { class: "settings-content search-content bookmarks-content",
            h1 { {Message::Bookmarks.text()} }
            match result.as_ref() {
                Some(Ok(notes)) => rsx! {
                    if notes.items.is_empty() {
                        EmptyState { title: Message::BookmarksEmpty.text(), description: Message::BookmarksHint.text(), kind: "bookmarks" }
                    } else {
                        div { class: "search-results",
                            for note in notes.items.iter() {
                                NoteCard { key: "{note.id}", note: note.clone() }
                            }
                        }
                    }
                    if !cursors.read().is_empty() || notes.next_cursor.is_some() {
                        nav { class: "pager", aria_label: Message::Bookmarks.text(),
                            if !cursors.read().is_empty() {
                                button { r#type: "button", class: "button", onclick: move |_| { cursors.write().pop(); }, {Message::BookmarksPrevious.text()} }
                            }
                            if let Some(cursor) = notes.next_cursor.clone() {
                                button { r#type: "button", class: "button", onclick: move |_| cursors.write().push(cursor.clone()), {Message::BookmarksNext.text()} }
                            }
                        }
                    }
                },
                Some(Err(err)) => rsx! {
                    ErrorNotice { message: err.to_string() }
                    button { r#type: "button", class: "button", onclick: move |_| page.restart(), {Message::BookmarksRetry.text()} }
                },
                None => rsx! { Loading {} },
            }
        }
    }
}
