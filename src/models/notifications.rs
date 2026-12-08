use super::{account::Account, emoji::EmojiOccurrence, note::Note, note_html::HtmlBody};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub kind: String,
    pub actor: Account,
    pub note_id: Option<String>,
    /// Reaction token, kept separate from the body of the note it targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welcome: Option<String>,
    /// Same-origin icon for a custom reaction emoji this instance can serve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction_icon_url: Option<String>,
    pub created_at: String,
    pub read: bool,
}

/// Minimal display projection. It carries no attachments or subject author profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationNote {
    pub public_id: String,
    pub remote: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extension_properties: BTreeMap<String, serde_json::Value>,
    pub body: NotificationBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationBody {
    Warning(String),
    Mfm {
        text: String,
        emojis: Vec<String>,
    },
    Html(HtmlBody),
    Plain {
        text: String,
        emojis: Vec<EmojiOccurrence>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationPage {
    pub items: Vec<Notification>,
    /// Compact previews for non-reply events, keyed by note id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, NotificationNote>,
    /// Full, viewer-readable reply notes, keyed by the notification's note id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reply_notes: BTreeMap<String, Note>,
    /// Full, viewer-readable quoting notes, keyed by the notification's note id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quote_notes: BTreeMap<String, Note>,
    pub next_cursor: Option<String>,
}
