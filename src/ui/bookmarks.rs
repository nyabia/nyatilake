pub(super) mod actions;
mod panel;

use super::{
    feed::NoteCard,
    i18n::Message,
    shared::{EmptyState, ErrorNotice, Loading},
    AppState,
};
use crate::api::bookmarks;
use dioxus::prelude::*;
use lucide_dioxus::{FolderCog, FolderPlus};
use std::rc::Rc;

#[component]
pub(super) fn SavedNotes() -> Element {
    let state = use_context::<AppState>();
    let Some(owner) = state.account.read().as_ref().map(|a| a.id.clone()) else {
        return rsx! {};
    };
    rsx! { SavedByOwner { key: "{owner}", owner: owner.clone() } }
}

#[component]
fn SavedByOwner(owner: String) -> Element {
    let state = use_context::<AppState>();
    let mut filter = use_signal(String::new);
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let load_owner = owner.clone();
    let mut folders = use_resource(move || {
        let _ = (state.bookmark_revision)();
        bookmarks::folders(load_owner.clone(), None)
    });
    let result = folders.read();
    let items = result.as_ref().and_then(|result| result.as_ref().ok());
    let has_folders = items.is_some_and(|items| !items.is_empty());
    let current = filter.read();
    let selected = items
        .and_then(|items| {
            items
                .iter()
                .find(|folder| folder.id.as_str() == current.as_str())
        })
        .map(|folder| folder.id.clone());

    rsx! {
        section { class: "settings-content search-content bookmarks-content",
            header { class: "bookmark-heading",
                h1 { {Message::Bookmarks.text()} }
                if let Some(items) = items {
                    div { class: "bookmark-folder-tools",
                        if has_folders {
                            label { class: "bookmark-folder-filter",
                                span { {Message::BookmarkView.text()} }
                                select { onchange: move |event| filter.set(event.value()),
                                    option { value: "", selected: selected.is_none(), {Message::BookmarkAll.text()} }
                                    for folder in items {
                                        option { key: "{folder.id}", value: "{folder.id}", selected: selected.as_ref() == Some(&folder.id), "{folder.name}" }
                                    }
                                }
                            }
                        }
                        button { r#type: "button", class: "text-button bookmark-folder-launch",
                            aria_haspopup: "dialog", onmounted: move |event| trigger.set(Some(event.data())),
                            onclick: move |_| state.bookmark_actions.open_folders(has_folders, trigger.peek().clone()),
                            span { aria_hidden: "true",
                                if has_folders { FolderCog {} } else { FolderPlus {} }
                            }
                            {if has_folders { Message::BookmarkFolders } else { Message::BookmarkCreateFolder }.text()}
                        }
                    }
                }
            }
            if let Some(Err(err)) = result.as_ref() {
                ErrorNotice { message: err.to_string() }
                button { r#type: "button", class: "button button-small", onclick: move |_| folders.restart(), {Message::BookmarksRetry.text()} }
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
        bookmarks::page(owner.clone(), folder.clone(), before)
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
