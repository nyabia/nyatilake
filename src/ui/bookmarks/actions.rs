use super::{AppState, Message};
use crate::{api::bookmark_folders, models::{BookmarkEdit, Note}};
use dioxus::prelude::*;

#[derive(Clone)]
struct Removed { note: Note, token: String }

#[derive(Clone, Copy)]
pub(in crate::ui) struct Actions {
    pub panel: Signal<Option<Option<Note>>>,
    pub pending: Signal<bool>,
    removed: Signal<Option<Removed>>,
    error: Signal<Option<String>>,
}

impl Actions {
    pub(in crate::ui) fn new() -> Self {
        Self { panel: Signal::new(None), pending: Signal::new(false), removed: Signal::new(None), error: Signal::new(None) }
    }

    pub(in crate::ui) fn clear(mut self) {
        self.panel.set(None);
        self.pending.set(false);
        self.removed.set(None);
        self.error.set(None);
    }

    pub(in crate::ui) fn toggle(self, state: AppState, note: Note) {
        let edit = BookmarkEdit::Save { note_id: note.id.clone(), bookmarked: !note.bookmarked };
        self.change(state, note, edit);
    }

    fn change(mut self, state: AppState, note: Note, edit: BookmarkEdit) {
        let Some(owner) = state.account.peek().as_ref().map(|a| a.id.clone()) else { return; };
        if *self.pending.peek() { return; }
        let viewer = *state.viewer_revision.peek();
        let saved = !matches!(edit, BookmarkEdit::Save { bookmarked: false, .. });
        self.pending.set(true);
        self.error.set(None);
        dioxus::core::spawn_forever(async move {
            let result = bookmark_folders::change(owner, edit).await;
            if viewer != *state.viewer_revision.peek() { return; }
            self.pending.set(false);
            match result {
                Ok(token) => {
                    if let Some(token) = token {
                        self.removed.set(Some(Removed { note: note.clone(), token: token.clone() }));
                        #[cfg(all(feature = "web", target_arch = "wasm32"))]
                        dioxus::core::spawn_forever(async move {
                            gloo_timers::future::TimeoutFuture::new(8_000).await;
                            if self.removed.peek().as_ref().is_some_and(|undo| undo.token == token) { self.removed.set(None); }
                        });
                    } else if self.removed.peek().as_ref().is_some_and(|old| old.note.id == note.id) {
                        self.removed.set(None);
                    }
                    state.set_bookmarked(note, saved);
                }
                Err(err) => self.error.set(Some(err.to_string())),
            }
        });
    }
}

#[component]
pub(in crate::ui) fn BookmarkOverlays() -> Element {
    let state = use_context::<AppState>();
    let mut actions = state.bookmark_actions;
    let Some(owner) = state.account.read().as_ref().map(|a| a.id.clone()) else { return rsx! {}; };
    rsx! {
        if let Some(note) = (actions.panel)() {
            super::panel::FolderDialog { key: "{owner}", owner: owner.clone(), note }
        }
        if let Some(error) = (actions.error)() {
            div { class: "bookmark-badge", role: "alert", "{error}"
                button { class: "text-button", onclick: move |_| actions.error.set(None), {Message::BookmarkClose.text()} }
            }
        } else if let Some(removed) = (actions.removed)() {
            div { class: "bookmark-badge", role: "status",
                span { {Message::BookmarkRemoved.text()} }
                button { class: "button", disabled: (actions.pending)(), onclick: move |_| {
                    actions.change(state, removed.note.clone(), BookmarkEdit::Undo { token: removed.token.clone() });
                }, {Message::BookmarkUndo.text()} }
            }
        }
    }
}
