use super::attachments::PendingFile;
use crate::models::{Note, PollDraft, RedraftSeed, Visibility};
use dioxus::prelude::*;

/// An open redraft of one of the viewer's own notes. The original stays
/// visible until the replacement is published (or explicitly deleted from
/// inside the composer). Kept in `AppState` so closing and reopening the
/// dialog cannot discard typed content or the seed request id.
#[derive(Clone, PartialEq)]
pub struct RedraftSession {
    pub original: Note,
    pub seed: Option<RedraftSeed>,
    pub loading: bool,
    pub error: Option<String>,
    pub deleted: bool,
    /// An early deletion is in flight; the receipt is applied by the
    /// `AppState`-owned task even if the composer unmounts first.
    pub deleting: bool,
    /// Failure of an early deletion, kept with the session so it survives a
    /// close and can be retried without losing the draft.
    pub delete_error: Option<String>,
    /// The server rejected a publish/delete because the original was edited
    /// elsewhere. Reopening refetches the seed (keeping the draft) so the next
    /// attempt carries the current revision.
    pub stale_seed: bool,
}

impl RedraftSession {
    pub fn ready(&self) -> bool {
        self.seed.is_some() && !self.loading && self.error.is_none()
    }

    pub fn request_id(&self) -> Option<&str> {
        self.seed
            .as_ref()
            .map(|seed| seed.input.request_id.as_str())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct DraftState {
    pub(super) text: Signal<String>,
    pub(super) cw: Signal<String>,
    pub(super) cw_open: Signal<bool>,
    pub(in crate::ui) visibility: Signal<Visibility>,
    pub(in crate::ui) allow_quotes: Signal<bool>,
    pub(super) files: Signal<Vec<PendingFile>>,
    pub(super) poll: Signal<Option<PollDraft>>,
    pub(in crate::ui) request_id: Signal<Option<String>>,
    pub(super) preview: Signal<bool>,
    pub(super) owner: Signal<Option<String>>,
    pub(super) generation: Signal<u64>,
    /// Attachments added while redrafting must not invalidate the seed request
    /// id: the server ties replay and early deletion to that exact value.
    pub(crate) redraft: Signal<bool>,
}

#[derive(Default)]
pub struct DraftValues {
    text: String,
    cw: String,
    cw_open: bool,
    visibility: Visibility,
    allow_quotes: bool,
    files: Vec<PendingFile>,
    poll: Option<PollDraft>,
    request_id: Option<String>,
    preview: bool,
}

impl DraftValues {
    pub fn has_content(&self) -> bool {
        !self.text.is_empty()
            || !self.cw.is_empty()
            || !self.files.is_empty()
            || self.poll.is_some()
    }

    /// Replaces the request id without touching the writing (redraft revision
    /// refresh).
    pub fn adopt_request_id(&mut self, request_id: String) {
        self.request_id = Some(request_id);
    }

    /// Follows a changed original only where the writer did not override the
    /// seed value.
    pub fn adopt_seed_metadata(
        &mut self,
        old_visibility: Visibility,
        old_allow_quotes: bool,
        visibility: Visibility,
        allow_quotes: bool,
    ) {
        if self.visibility == old_visibility {
            self.visibility = visibility;
        }
        if self.allow_quotes == old_allow_quotes {
            self.allow_quotes = allow_quotes;
        }
    }

    pub fn from_seed(seed: &RedraftSeed) -> Self {
        let input = &seed.input;
        Self {
            text: input.text.clone(),
            cw: input.cw.clone().unwrap_or_default(),
            cw_open: input.cw.is_some(),
            visibility: input.visibility,
            allow_quotes: input.allow_quotes,
            files: seed
                .attachments
                .iter()
                .cloned()
                .map(PendingFile::stored)
                .collect(),
            poll: input.poll.clone(),
            request_id: Some(input.request_id.clone()),
            preview: false,
        }
    }
}

impl DraftState {
    pub fn clear(mut self) {
        self.redraft.set(false);
        self.load(None, Visibility::Public, None);
    }

    pub fn load(
        mut self,
        values: Option<DraftValues>,
        visibility: Visibility,
        owner: Option<String>,
    ) {
        self.generation += 1;
        let values = values.unwrap_or_else(|| DraftValues {
            visibility,
            ..Default::default()
        });
        self.text.set(values.text);
        self.cw.set(values.cw);
        self.cw_open.set(values.cw_open);
        self.visibility.set(values.visibility);
        self.allow_quotes.set(values.allow_quotes);
        self.files.set(values.files);
        self.poll.set(values.poll);
        self.request_id.set(values.request_id);
        self.preview.set(values.preview);
        self.owner.set(owner);
    }

    pub fn snapshot(self) -> DraftValues {
        DraftValues {
            text: self.text.peek().clone(),
            cw: self.cw.peek().clone(),
            cw_open: *self.cw_open.peek(),
            visibility: *self.visibility.peek(),
            allow_quotes: *self.allow_quotes.peek(),
            files: self.files.peek().clone(),
            poll: self.poll.peek().clone(),
            request_id: self.request_id.peek().clone(),
            preview: *self.preview.peek(),
        }
    }

    pub fn new(visibility: Visibility) -> Self {
        Self {
            text: Signal::new(String::new()),
            cw: Signal::new(String::new()),
            cw_open: Signal::new(false),
            visibility: Signal::new(visibility),
            allow_quotes: Signal::new(false),
            files: Signal::new(Vec::new()),
            poll: Signal::new(None),
            request_id: Signal::new(None),
            preview: Signal::new(false),
            owner: Signal::new(None),
            generation: Signal::new(0),
            redraft: Signal::new(false),
        }
    }
}
