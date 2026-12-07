use super::{attachments::PendingFile, DraftState};
use crate::ui::{
    i18n::Message,
    image_crop::{CropEditor, CropTarget},
    image_crop_source::{load_owned_image, same_file},
    AppState,
};
use dioxus::{html::FileData, prelude::*};
use uuid::Uuid;

#[derive(Clone)]
enum Source {
    Local(FileData),
    Stored { id: String, url: String },
}

impl Source {
    fn matches(&self, file: &PendingFile) -> bool {
        match self {
            Self::Local(original) => file
                .local_file()
                .is_some_and(|current| same_file(current, original)),
            Self::Stored { id, url } => file.stored_attachment().is_some_and(|current| {
                !current.unavailable && &current.id == id && &current.url == url
            }),
        }
    }
}

#[derive(Clone)]
struct Session {
    id: Uuid,
    key: Uuid,
    draft: DraftState,
    generation: u64,
    viewer: u64,
    source: Source,
    downloaded: Option<FileData>,
}

impl Session {
    fn file(&self) -> Option<&FileData> {
        match &self.source {
            Source::Local(file) => Some(file),
            Source::Stored { .. } => self.downloaded.as_ref(),
        }
    }

    fn matches(&self, file: &PendingFile) -> bool {
        file.key == self.key && self.source.matches(file)
    }

    fn is_current(&self, state: AppState, open: Option<Signal<bool>>) -> bool {
        let account = state.account.peek();
        let owner = self.draft.owner.peek();
        let same_owner = account
            .as_ref()
            .is_some_and(|account| account.host.is_none() && owner.as_ref() == Some(&account.id));
        if !same_owner
            || self.viewer != *state.viewer_revision.peek()
            || self.generation != *self.draft.generation.peek()
        {
            return false;
        }
        if let Some(open) = open {
            if !*open.peek() || state.composer_edit.peek().is_some() {
                return false;
            }
            let shown = if *state.composer_redraft.peek() {
                state.redraft_draft
            } else if state.composer_parent.peek().is_some() {
                state.reply_draft
            } else {
                state.composer_draft
            };
            if self.draft != shown {
                return false;
            }
        }
        if let Source::Stored { id, url } = &self.source {
            return state.redraft.peek().as_ref().is_some_and(|session| {
                !session.deleting
                    && session.ready()
                    && session.seed.as_ref().is_some_and(|seed| {
                        seed.attachments
                            .iter()
                            .any(|file| &file.id == id && &file.url == url && !file.unavailable)
                    })
            });
        }
        true
    }
}

#[derive(Clone, Copy)]
pub(super) struct AttachmentCrop {
    active: Signal<Option<Session>>,
    pub(super) open: Callback<Uuid>,
    apply: Callback<(Uuid, FileData)>,
}

impl AttachmentCrop {
    pub(super) fn is_active(self) -> bool {
        self.active.peek().is_some()
    }

    pub(super) fn is_open(self) -> bool {
        self.active
            .peek()
            .as_ref()
            .is_some_and(|session| session.file().is_some())
    }

    pub(super) fn loading(self) -> bool {
        self.active
            .read()
            .as_ref()
            .is_some_and(|session| session.file().is_none())
    }

    pub(super) fn editor(
        self,
        state: AppState,
        modal: Option<Signal<bool>>,
        max_bytes: u64,
    ) -> Element {
        let session = self.active.read();
        let Some(session) = session
            .as_ref()
            .filter(|session| session.is_current(state, modal))
        else {
            return VNode::empty();
        };
        let Some(file) = session.file().cloned() else {
            return VNode::empty();
        };
        let id = session.id;
        let mut active = self.active;
        rsx! {
            CropEditor { key: "{id}", file, target: CropTarget::Attachment, max_bytes,
                on_apply: move |file| self.apply.call((id, file)),
                on_cancel: move |_| {
                    if active.peek().as_ref().is_some_and(|session| session.id == id) {
                        active.set(None);
                    }
                },
            }
        }
    }
}

pub(super) fn use_attachment_crop(
    draft: DraftState,
    modal: Option<Signal<bool>>,
    enabled: bool,
    mut error: Signal<Option<String>>,
    invalidate: Callback<()>,
) -> AttachmentCrop {
    let state = use_context::<AppState>();
    let mut active = use_signal(|| None::<Session>);
    let open = use_callback(move |key: Uuid| {
        if !enabled || active.peek().is_some() {
            return;
        }
        let Some(session) = start(draft, key, *state.viewer_revision.peek()) else {
            return;
        };
        if !session.is_current(state, modal) {
            return;
        }

        error.set(None);
        if let Source::Stored { url, .. } = &session.source {
            let id = session.id;
            let url = url.clone();
            let max_bytes = *state.max_upload_bytes.peek();
            active.set(Some(session));
            spawn(async move {
                let file = load_owned_image(&url, max_bytes).await;
                let Some(mut session) = active
                    .peek()
                    .as_ref()
                    .filter(|session| session.id == id)
                    .cloned()
                else {
                    return;
                };
                if !session.is_current(state, modal)
                    || !draft.files.peek().iter().any(|f| session.matches(f))
                {
                    active.set(None);
                } else if let Some(file) = file {
                    session.downloaded = Some(file);
                    active.set(Some(session));
                } else {
                    active.set(None);
                    error.set(Some(Message::CropOriginalFailed.text()));
                }
            });
        } else {
            active.set(Some(session));
        }
    });

    use_effect(move || {
        let _ = (state.viewer_revision)();
        let _ = (state.composer_redraft)();
        let _ = state.redraft.read();
        let _ = state.composer_parent.read();
        let _ = (state.composer_edit)();
        let _ = modal.map(|open| open());
        let stale = active.read().as_ref().is_some_and(|session| {
            let _ = (session.draft.generation)();
            !session.is_current(state, modal)
                || !session
                    .draft
                    .files
                    .read()
                    .iter()
                    .any(|f| session.matches(f))
        });
        if stale {
            active.set(None);
        }
    });

    let apply = use_callback(move |(id, result): (Uuid, FileData)| {
        let Some(session) = active
            .peek()
            .as_ref()
            .filter(|session| session.id == id)
            .cloned()
        else {
            return;
        };
        active.set(None);
        if draft != session.draft
            || !session.is_current(state, modal)
            || session
                .file()
                .is_none_or(|original| same_file(original, &result))
        {
            return;
        }
        let mut files = draft.files;
        let mut pending = files.write();
        let Some(file) = pending.iter_mut().find(|file| session.matches(file)) else {
            return;
        };
        file.replace_with_crop(result);
        drop(pending);
        invalidate.call(());
    });
    AttachmentCrop {
        active,
        open,
        apply,
    }
}

fn start(draft: DraftState, key: Uuid, viewer: u64) -> Option<Session> {
    let files = draft.files.peek();
    let file = files.iter().find(|file| file.key == key)?;
    if !file.can_crop(*draft.redraft.peek()) {
        return None;
    }
    let source = if let Some(file) = file.local_file() {
        Source::Local(file.clone())
    } else {
        let file = file.stored_attachment()?;
        Source::Stored {
            id: file.id.clone(),
            url: file.url.clone(),
        }
    };
    Some(Session {
        id: Uuid::new_v4(),
        key,
        draft,
        generation: *draft.generation.peek(),
        viewer,
        source,
        downloaded: None,
    })
}
