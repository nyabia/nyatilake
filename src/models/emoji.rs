use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiOccurrence {
    pub start: usize,
    pub name: String,
    #[serde(default)]
    pub image_alt: bool,
}

impl EmojiOccurrence {
    pub fn token(&self) -> String {
        if self.image_alt {
            format!("[:{}:]", self.name)
        } else {
            format!(":{}:", self.name)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiPage {
    pub names: Vec<String>,
    #[serde(default)]
    pub categories: std::collections::BTreeMap<String, String>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiPickerGroup {
    pub category: Option<String>,
    pub first_name: String,
}

/// Administrator-facing metadata stored beside a local emoji. `allowed_roles`
/// keeps Misskey role IDs for display and federation decisions; NyatiLake has
/// no role model of its own, so it does not invent local roles for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiMetadata {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub allowed_roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub has_preview: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiAdminPage {
    pub emojis: Vec<EmojiMetadata>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiCategoryCount {
    pub category: Option<String>,
    pub count: i64,
}

/// One canonical remote emoji the server has already observed, grouped by
/// `(host, name)`. `preview_url` is a same-origin route, never a peer URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEmojiItem {
    pub host: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEmojiPage {
    pub items: Vec<RemoteEmojiItem>,
    pub next_cursor: Option<String>,
}

/// Payload for copying a remote emoji image and its metadata into this
/// instance, mirroring Misskey's `admin/emoji/copy` fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiImport {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default, alias = "isSensitive")]
    pub sensitive: bool,
    #[serde(default, alias = "localOnly")]
    pub local_only: bool,
    #[serde(default, alias = "roleIdsThatCanBeUsedThisEmojiAsReaction")]
    pub allowed_roles: Vec<String>,
}

/// Explicit metadata update for an existing local emoji. Every field replaces
/// the stored value; an empty category or license clears it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiMetadataUpdate {
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub allowed_roles: Vec<String>,
}

pub(crate) fn preview_route(host: &str, name: &str) -> String {
    format!("/known-remote-emoji-icons/{host}/{name}")
}

pub fn is_emoji_name(name: &str) -> bool {
    (1..=100).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Visits `:shortcode:` tokens in a plain string by byte offset. Display names
/// use the same name rules as note bodies but never full MFM markup.
pub fn visit_emoji_shortcodes<'a>(text: &'a str, mut visit: impl FnMut(usize, &'a str)) {
    let bytes = text.as_bytes();
    let mut cursor = 0;
    while let Some(offset) = bytes[cursor..].iter().position(|byte| *byte == b':') {
        let start = cursor + offset;
        let Some(end) = bytes[start + 1..].iter().position(|byte| *byte == b':') else {
            break;
        };
        let name = &text[start + 1..start + 1 + end];
        if is_emoji_name(name) {
            visit(start, name);
            cursor = start + end + 2;
        } else {
            cursor = start + 1;
        }
    }
}

pub fn local_emoji_name(reaction: &str) -> Option<&str> {
    reaction
        .strip_prefix(':')?
        .strip_suffix(':')
        .filter(|name| is_emoji_name(name))
}

#[cfg(feature = "server")]
pub const REACTION_CHOICES: &[&str] = &["❤️", "👍", "🎉", "😂", "😮", "😢", "🐈"];
