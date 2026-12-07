use super::{AppState, Message};
use crate::{
    api::bookmarks,
    models::{bookmark_folders::BookmarkEdit, note::Note},
};
use dioxus::prelude::*;
use std::rc::Rc;

#[derive(Clone, PartialEq)]
pub(super) enum FolderMode {
    Create,
    Manage,
    File(Rc<Note>),
}

#[derive(Clone)]
pub(super) struct FolderPanel {
    pub mode: FolderMode,
    pub trigger: Option<Rc<MountedData>>,
}

impl PartialEq for FolderPanel {
    fn eq(&self, other: &Self) -> bool {
        self.mode == other.mode
            && match (&self.trigger, &other.trigger) {
                (Some(trigger), Some(other)) => Rc::ptr_eq(trigger, other),
                (None, None) => true,
                _ => false,
            }
    }
}

#[derive(Clone)]
struct Removed {
    note: Note,
    token: String,
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct Actions {
    panel: Signal<Option<FolderPanel>>,
    pub pending: Signal<bool>,
    removed: Signal<Option<Removed>>,
    error: Signal<Option<String>>,
}

impl Actions {
    pub(in crate::ui) fn new() -> Self {
        Self {
            panel: Signal::new(None),
            pending: Signal::new(false),
            removed: Signal::new(None),
            error: Signal::new(None),
        }
    }

    pub(super) fn open_folders(mut self, has_folders: bool, trigger: Option<Rc<MountedData>>) {
        let mode = if has_folders {
            FolderMode::Manage
        } else {
            FolderMode::Create
        };
        self.panel.set(Some(FolderPanel { mode, trigger }));
    }

    pub(in crate::ui) fn file_note(mut self, note: Rc<Note>, trigger: Option<Rc<MountedData>>) {
        self.panel.set(Some(FolderPanel {
            mode: FolderMode::File(note),
            trigger,
        }));
    }

    pub(super) fn close_folder_panel(mut self) {
        self.panel.set(None);
    }

    pub(in crate::ui) fn clear(mut self) {
        self.panel.set(None);
        self.pending.set(false);
        self.removed.set(None);
        self.error.set(None);
    }

    pub(in crate::ui) fn toggle(self, state: AppState, note: Note) {
        let edit = BookmarkEdit::Save {
            note_id: note.id.clone(),
            bookmarked: !note.bookmarked,
        };
        self.change(state, note, edit);
    }

    fn change(mut self, state: AppState, note: Note, edit: BookmarkEdit) {
        let Some(owner) = state.account.peek().as_ref().map(|a| a.id.clone()) else {
            return;
        };
        if *self.pending.peek() {
            return;
        }
        let viewer = *state.viewer_revision.peek();
        let saved = !matches!(
            edit,
            BookmarkEdit::Save {
                bookmarked: false,
                ..
            }
        );
        self.pending.set(true);
        self.error.set(None);
        dioxus::core::spawn_forever(async move {
            let result = bookmarks::change(owner, edit).await;
            if viewer != *state.viewer_revision.peek() {
                return;
            }
            self.pending.set(false);
            match result {
                Ok(token) => {
                    if let Some(token) = token {
                        self.removed.set(Some(Removed {
                            note: note.clone(),
                            token: token.clone(),
                        }));
                        #[cfg(all(feature = "web", target_arch = "wasm32"))]
                        dioxus::core::spawn_forever(async move {
                            gloo_timers::future::TimeoutFuture::new(8_000).await;
                            if self
                                .removed
                                .peek()
                                .as_ref()
                                .is_some_and(|undo| undo.token == token)
                            {
                                self.removed.set(None);
                            }
                        });
                    } else if self
                        .removed
                        .peek()
                        .as_ref()
                        .is_some_and(|old| old.note.id == note.id)
                    {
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
    let Some(owner) = state.account.read().as_ref().map(|a| a.id.clone()) else {
        return rsx! {};
    };
    rsx! {
        if let Some(panel) = (actions.panel)() {
            super::panel::FolderDialog { key: "{owner}", owner: owner.clone(), panel }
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
