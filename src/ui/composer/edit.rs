use super::{api, server_status, AppState, Attachment, Note, NoteRevision, PendingFile};
use crate::{models::compose::MAX_NOTE_BODY_CHARS, ui::i18n::Message};
use dioxus::prelude::*;
use std::rc::Rc;

#[component]
pub(super) fn EditFederationNotice() -> Element {
    rsx! {
        super::AccountNotice { notice: super::Notice::Edit, class: "composer-direct-hint",
            div { {Message::RevisionHint.text()} }
            div { {Message::EditFederationNotice.text()} }
        }
    }
}

#[derive(Default)]
pub(in crate::ui) struct EditSession {
    pub(super) public_id: String,
    pub(super) text: String,
    pub(super) cw: String,
    pub(super) cw_open: bool,
    pub(super) text_dirty: bool,
    pub(super) cw_dirty: bool,
    pub(super) allow_quotes: Option<bool>,
    pub(super) allow_quotes_dirty: bool,
    pub(super) revision: Option<i32>,
    pub(super) working: bool,
    pub(super) conflict: bool,
    pub(super) latest: Option<(
        NoteRevision,
        std::collections::BTreeMap<String, serde_json::Value>,
    )>,
    pub(super) preview_files: Option<Vec<PendingFile>>,
    pub(super) error: Option<String>,
}

impl EditSession {
    fn dirty(&self) -> bool {
        self.text_dirty || self.cw_dirty || self.allow_quotes_dirty
    }
}

async fn lookup_note(id: String, generation: Signal<u64>, viewer: u64) -> Option<Note> {
    let mut notes = api::notes::lookup_notes(vec![id]).await.ok()?;
    if *generation.peek() == viewer {
        notes.pop()
    } else {
        None
    }
}

impl AppState {
    pub(in crate::ui) fn suspend_edit(mut self) {
        if let Some(id) = self.composer_edit.write().take() {
            let mut sessions = self.edit_sessions.write();
            if sessions
                .get(&id)
                .is_some_and(|s| !s.dirty() && !s.working && s.error.is_none())
            {
                sessions.remove(&id);
            }
        }
    }

    pub(in crate::ui) fn open_edit(
        mut self,
        id: String,
        public_id: String,
        attachments: Option<Vec<Attachment>>,
        trigger: Option<Rc<MountedData>>,
    ) {
        if *self.composer_open.peek() {
            return;
        }
        self.suspend_edit();
        self.composer_parent.set(None);
        self.composer_redraft.set(false);
        self.composer_edit.set(Some(id.clone()));
        self.composer_trigger.set(trigger);
        self.composer_open.set(true);

        let mut sessions = self.edit_sessions.write();
        let session = sessions.entry(id.clone()).or_default();
        session.public_id = public_id;
        if let Some(attachments) = attachments {
            session.preview_files =
                Some(attachments.into_iter().map(PendingFile::stored).collect());
        }
        let load = !session.dirty()
            && !session.working
            && !session.conflict
            && (session.revision.is_none() || session.error.is_none());
        drop(sessions);
        if load {
            self.load_edit(id);
        }
    }

    pub(super) fn update_edit(mut self, id: &str, update: impl FnOnce(&mut EditSession)) {
        if let Some(session) = self.edit_sessions.write().get_mut(id) {
            update(session);
        }
    }

    pub(super) fn load_edit(mut self, id: String) {
        let public_id = {
            let mut sessions = self.edit_sessions.write();
            let Some(session) = sessions.get_mut(&id).filter(|session| !session.working) else {
                return;
            };
            session.error = None;
            session.working = true;
            session.public_id.clone()
        };
        let generation = self.composer_draft.generation;
        let viewer = *generation.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::notes::note_revisions(public_id, None).await;
            if *generation.peek() != viewer {
                return;
            }

            let mut missing_media = false;
            self.update_edit(&id, |session| {
                session.working = false;
                match result {
                    Ok(history) if history.editable && history.note_id == id => {
                        if let Some(current) = history.items.into_iter().next() {
                            if !session.allow_quotes_dirty {
                                session.allow_quotes = history.allow_quotes;
                            }
                            missing_media = session.preview_files.is_none();
                            session.revision = Some(current.revision);
                            if session.conflict {
                                if !session.text_dirty {
                                    session.text.clone_from(&current.body);
                                }
                                if !session.cw_dirty {
                                    session.cw_open = current.cw.is_some();
                                    session.cw = current.cw.clone().unwrap_or_default();
                                }
                                session.latest = Some((current, history.extension_properties));
                            } else {
                                session.text = current.body;
                                session.cw_open = current.cw.is_some();
                                session.cw = current.cw.unwrap_or_default();
                            }
                            session.conflict = false;
                        } else {
                            session.error = Some(Message::EditUnavailable.text());
                        }
                    }
                    Ok(_) => session.error = Some(Message::EditUnavailable.text()),
                    Err(err) => {
                        session.error = Some(format!("{} {err}", Message::EditLoadFailed.text()))
                    }
                }
            });

            if missing_media {
                if let Some(note) = lookup_note(id.clone(), generation, viewer).await {
                    let files = note
                        .attachments
                        .into_iter()
                        .map(PendingFile::stored)
                        .collect();
                    self.update_edit(&id, |session| session.preview_files = Some(files));
                }
            }
        });
    }

    pub(super) fn save_edit(mut self, id: String) {
        let (revision, text, cw, allow_quotes) = {
            let mut sessions = self.edit_sessions.write();
            let Some(session) = sessions.get_mut(&id).filter(|s| !s.working && !s.conflict) else {
                return;
            };
            let Some(revision) = session.revision else {
                return;
            };
            if session.text.chars().count() > MAX_NOTE_BODY_CHARS {
                return;
            }
            session.error = None;
            session.working = true;
            (
                revision,
                session.text.clone(),
                session.cw_open.then(|| session.cw.clone()),
                session
                    .allow_quotes_dirty
                    .then_some(session.allow_quotes)
                    .flatten(),
            )
        };
        let generation = self.composer_draft.generation;
        let viewer = *generation.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::notes::edit_note(id.clone(), revision, text, cw, allow_quotes).await;
            if *generation.peek() != viewer {
                return;
            }
            match result {
                Ok(()) => {
                    self.edit_sessions.write().remove(&id);
                    if *self.composer_open.peek() && self.composer_edit.peek().as_ref() == Some(&id)
                    {
                        self.close_composer();
                    }
                    // Use the authoritative note without invalidating the saved list.
                    self.note_version += 1;
                    let access = *self.viewer_revision.peek();
                    let ids = super::super::bookmarks::edit_lookup_ids(self, id);
                    let notes = api::notes::lookup_notes(ids).await;
                    if *generation.peek() != viewer || *self.viewer_revision.peek() != access {
                        return;
                    }
                    if let Ok(notes) = notes {
                        for note in notes {
                            self.note_changed(note);
                        }
                    }
                    self.refresh();
                }
                Err(err) => self.update_edit(&id, |session| {
                    session.working = false;
                    session.conflict = server_status(&err) == Some(409);
                    if session.conflict {
                        session.latest = None;
                        session.error = Some(Message::EditConflict.text());
                    } else {
                        session.error = Some(format!("{} {err}", Message::EditSaveFailed.text()));
                    }
                }),
            }
        });
    }
}
