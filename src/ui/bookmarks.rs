pub(super) mod actions;
mod panel;

use super::{
    feed::NoteCard,
    i18n::Message,
    shared::{EmptyState, ErrorNotice, Loading},
    AppState,
};
use crate::api::bookmark_folders;
use dioxus::prelude::*;

#[component]
pub(super) fn SavedNotes() -> Element {
    let state = use_context::<AppState>();
    let Some(owner) = state.account.read().as_ref().map(|a| a.id.clone()) else { return rsx! {}; };
    rsx! { SavedByOwner { key: "{owner}", owner: owner.clone() } }
}

#[component]
fn SavedByOwner(owner: String) -> Element {
    let mut state = use_context::<AppState>();
    let mut filter = use_signal(String::new);
    let load_owner = owner.clone();
    let mut folders = use_resource(move || {
        let _ = (state.bookmark_revision)();
        bookmark_folders::folders(load_owner.clone(), None)
    });
    let current = filter();
    let selected = folders.read().as_ref().and_then(|result| result.as_ref().ok())
        .and_then(|items| items.iter().find(|f| f.id == current).map(|f| f.id.clone()));
    rsx! {
        section { class: "settings-content search-content bookmarks-content",
            h1 { {Message::Bookmarks.text()} }
            div { class: "bookmark-folder-toolbar",
                label { {Message::BookmarkView.text()}
                    select { onchange: move |event| filter.set(event.value()),
                        option { value: "", selected: selected.is_none(), {Message::BookmarkAll.text()} }
                        if let Some(Ok(items)) = folders.read().as_ref() {
                            for folder in items {
                                option { key: "{folder.id}", value: "{folder.id}", selected: selected.as_ref() == Some(&folder.id), "{folder.name}" }
                            }
                        }
                    }
                }
                button { class: "button", onclick: move |_| state.bookmark_actions.panel.set(Some(None)), {Message::BookmarkFolders.text()} }
            }
            if let Some(Err(err)) = folders.read().as_ref() {
                ErrorNotice { message: err.to_string() }
                button { class: "button", onclick: move |_| folders.restart(), {Message::BookmarksRetry.text()} }
            }
            SavedPage { key: "{selected:?}", owner: owner.clone(), folder: selected.clone() }
        }
    }
}

#[component]
fn SavedPage(owner: String, folder: Option<String>) -> Element {
    let state = use_context::<AppState>();
    let mut cursors = use_signal(Vec::<String>::new);
    let mut page = use_resource(move || {
        let _revision = (state.bookmark_revision)();
        let before = cursors.read().last().cloned();
        bookmark_folders::page(owner.clone(), folder.clone(), before)
    });
    let result = page.read();
    rsx! {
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
