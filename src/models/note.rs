use super::{
    account::{Account, AvatarSubject, NameEmoji},
    emoji::EmojiOccurrence,
    feed::FeedPage,
    note_html::HtmlBody,
    site::ShareMetadata,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod reply_parent;
#[cfg(feature = "server")]
pub(crate) use reply_parent::REPLY_EXCERPT_CHARS;
pub use reply_parent::{ReplyParentBody, ReplyParentSummary};

#[cfg(any(feature = "server", all(feature = "web", target_arch = "wasm32")))]
pub(crate) const MAX_NOTE_LOOKUP_IDS: usize = 200;

pub(crate) const MAX_THREAD_REPLY_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    #[default]
    Public,
    Home,
    Followers,
    Specified,
}

pub(crate) fn download_name(id: &str, mime: &str) -> String {
    let ext = match mime {
        "image/webp" => "webp",
        "image/png" | "image/apng" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        _ => "bin",
    };
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(128)
        .collect();
    let safe_id = if safe_id.is_empty() {
        "attachment"
    } else {
        &safe_id
    };
    format!("{safe_id}.{ext}")
}

impl Visibility {
    pub fn supports_quotes(self) -> bool {
        matches!(self, Self::Public | Self::Home)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    /// Full viewer URL for the image (or the media file for audio/video).
    pub url: String,
    /// The proxy download endpoint, or the viewer URL itself for direct storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    /// Smaller timeline image, when the server stored a separate preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blurhash: Option<String>,
    pub mime_type: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub size_bytes: Option<i64>,
    #[serde(default)]
    pub unavailable: bool,
    #[serde(default)]
    pub sensitive: bool,
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    pub count: i64,
    pub mine: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionParticipantPage {
    pub items: Vec<Account>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollChoice {
    pub text: String,
    pub votes: i32,
    pub mine: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePoll {
    #[serde(default)]
    pub totals_hidden: bool,
    pub choices: Vec<PollChoice>,
    pub multiple: bool,
    pub closed: bool,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenotePreview {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub poll: bool,
    #[serde(default)]
    pub title: Option<String>,
    pub public_id: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub author_name_emojis: Vec<NameEmoji>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar: Option<AvatarSubject>,
    pub excerpt: String,
    /// A quoted warning is a label, not display-transformable body text.
    #[serde(default)]
    pub warning_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlBody>,
    #[serde(
        default,
        skip_serializing_if = "super::mentions::MentionMedia::is_empty"
    )]
    pub mention_media: super::mentions::MentionMedia,
    /// Sorted zero-based Text leaf ordinals in this quote's HTML; never source IDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub literal_leaves: Vec<usize>,
    #[serde(default)]
    pub has_nested_quote: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excerpt_emojis: Vec<EmojiOccurrence>,
    #[serde(default)]
    pub remote_emojis: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCard {
    pub url: String,
    pub host: String,
    pub title: String,
    pub description: String,
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_card: Option<LinkCard>,
    #[serde(default)]
    pub recipient_handles: Vec<String>,
    #[serde(default)]
    pub allow_quotes: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub poll: Option<NotePoll>,
    #[serde(default)]
    pub my_renote_id: Option<String>,
    #[serde(default)]
    pub pure_renote: bool,
    #[serde(default)]
    pub has_renote: bool,
    #[serde(default)]
    pub renote: Option<RenotePreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renote_target: Option<Box<Note>>,
    pub public_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_site: Option<NoteSite>,
    pub id: String,
    pub author: Account,
    #[serde(default)]
    pub is_mfm: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_emojis: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub html_emojis: Vec<EmojiOccurrence>,
    pub text: String,
    /// Typed projection of retained remote HTML, served only for visible hydrated
    /// notes. `None` renders `text` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlBody>,
    /// Original web links for declared, unindexed remote mentions in MFM.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mfm_mention_urls: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "super::mentions::MentionMedia::is_empty"
    )]
    pub mention_media: super::mentions::MentionMedia,
    pub cw: Option<String>,
    pub visibility: Visibility,
    pub created_at: String,
    #[serde(default)]
    pub edited: bool,
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_parent: Option<ReplyParentSummary>,
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    pub reply_count: i64,
    #[serde(default)]
    pub bookmarked: bool,
    #[serde(default)]
    pub profile_pinned: bool,
    pub is_mine: bool,
    /// Idempotency receipt, projected only for the authenticated author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_publish_receipt: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_mention_handles: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteSite {
    pub name: String,
    pub has_icon: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<ShareMetadata>,
    #[serde(default)]
    pub ancestors: Vec<Note>,
    #[serde(default)]
    pub earlier_context_unavailable: bool,
    pub note: Note,
    pub replies: FeedPage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRevision {
    pub revision: i32,
    pub revised_at: String,
    pub body: String,
    pub cw: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRevisions {
    pub note_id: String,
    #[serde(default)]
    pub remote: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extension_properties: BTreeMap<String, serde_json::Value>,
    pub editable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_quotes: Option<bool>,
    pub items: Vec<NoteRevision>,
    /// The first row on the next page, for comparing this page's last version.
    pub older_neighbor: Option<NoteRevision>,
    pub next_before: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::Note;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn reads_existing_notes_without_a_source_url() {
        let payload = json!({
            "id": "1", "public_id": "1",
            "author": {"id": "1", "username": "a", "display_name": "a", "bio": "", "is_admin": false, "following": false},
            "text": "hello", "visibility": "public", "created_at": "2026-11-20T11:41:00Z",
            "attachments": [], "reactions": [], "reply_count": 0, "is_mine": false
        });
        let note = from_value::<Note>(payload).unwrap();
        assert_eq!(note.source_url, None);
        assert!(to_value(note).unwrap().get("source_url").is_none());
    }
}
