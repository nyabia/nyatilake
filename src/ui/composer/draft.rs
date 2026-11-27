use super::attachments::PendingFile;
use crate::models::{PollDraft, Visibility};
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub struct DraftState {
    pub(super) text: Signal<String>,
    pub(super) cw: Signal<String>,
    pub(super) cw_open: Signal<bool>,
    pub(super) visibility: Signal<Visibility>,
    pub(super) allow_quotes: Signal<bool>,
    pub(super) files: Signal<Vec<PendingFile>>,
    pub(super) poll: Signal<Option<PollDraft>>,
    pub(super) request_id: Signal<Option<String>>,
    pub(super) preview: Signal<bool>,
    pub(super) owner: Signal<Option<String>>,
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
}

impl DraftState {
    pub fn clear(self) {
        self.load(None, Visibility::Public, None);
    }

    pub fn load(
        mut self,
        values: Option<DraftValues>,
        visibility: Visibility,
        owner: Option<String>,
    ) {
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
        }
    }
}
