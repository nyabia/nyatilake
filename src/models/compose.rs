use super::note::{Attachment, Visibility};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_NOTE_BODY_CHARS: usize = 5_000;
pub(crate) const MAX_NOTE_CW_CHARS: usize = 200;
pub(crate) const MAX_ATTACHMENTS: usize = 4;
pub(crate) const MAX_ATTACHMENT_ALT_CHARS: usize = 1_500;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollDraft {
    pub choices: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
    pub expires_in_seconds: Option<i64>,
}

impl PollDraft {
    pub(crate) const MIN_CHOICES: usize = 2;
    pub(crate) const MAX_CHOICES: usize = 10;
    pub(crate) const MAX_CHOICE_CHARS: usize = 50;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteComposerSettings {
    pub allow_quotes: bool,
    pub notice_dismissed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateNote {
    #[serde(default)]
    pub recipient_handles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_recipient_handles: Option<Vec<String>>,
    #[serde(default)]
    pub quote_id: Option<String>,
    /// Omission uses the default for a new note or preserves the original policy in a redraft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_quotes: Option<bool>,
    #[serde(default)]
    pub poll: Option<PollDraft>,
    pub text: String,
    pub cw: Option<String>,
    pub visibility: Visibility,
    pub reply_to: Option<String>,
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub sensitive_attachment_ids: Vec<String>,
    #[serde(default)]
    pub attachment_alts: std::collections::BTreeMap<String, String>,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedraftSeed {
    pub input: CreateNote,
    pub attachments: Vec<Attachment>,
}
