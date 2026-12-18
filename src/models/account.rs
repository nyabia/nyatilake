use super::{
    feed::FeedPage, note::Note, profile_fields::ProfileField, relationships::Relationship,
    site::ShareMetadata,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_BIO_CHARS: usize = 500;

/// One `:shortcode:` a display name may render as an image, with the URL the
/// client should load. Every browser projection is a same-origin route on this
/// instance that rechecks visibility when it serves the bytes
/// (`/emoji-icons/{name}`, the account name-icon routes); a peer's raw URL is
/// never handed to the browser, so no origin leaks and no cross-site load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameEmoji {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub banner_url: Option<String>,
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub is_cat: bool,
    /// Validated public Person properties, keyed by absolute IRI.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extension_properties: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub extension_revision: i64,
    pub display_name: String,
    /// Shortcodes the display name may show as emoji images. The string in
    /// `display_name` stays the accessible title/label text either way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub name_emojis: Vec<NameEmoji>,
    pub bio: String,
    pub is_admin: bool,
    pub following: bool,
}

pub(crate) const FOLLOW_WELCOME: &str = "https://misskey-hub.net/ns#_misskey_followedMessage";

pub(crate) fn follow_welcome(value: &serde_json::Value) -> Option<&str> {
    value.as_str().filter(|text| {
        !text.trim().is_empty() && !text.contains('\0') && text.chars().count() <= 256
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileImage {
    Avatar,
    Banner,
}

pub(crate) fn avatar_preview_url(url: &str) -> String {
    let (path, query) = url.find('?').map_or((url, ""), |at| url.split_at(at));
    if path.starts_with("/media/") && path.matches('/').count() == 2 {
        format!("{path}/avatar{query}")
    } else if path.starts_with("/profile-media/") && path.ends_with("/avatar") {
        format!("{path}/preview{query}")
    } else {
        url.to_owned()
    }
}

impl Account {
    pub fn handle(&self) -> String {
        match &self.host {
            Some(host) => format!("{}@{host}", self.username),
            None => self.username.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarSubject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub initial: char,
    pub tone: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extension_properties: BTreeMap<String, serde_json::Value>,
}

impl AvatarSubject {
    pub(crate) fn new(
        username: &str,
        display_name: &str,
        avatar_url: Option<String>,
        host: Option<String>,
        extension_properties: BTreeMap<String, serde_json::Value>,
    ) -> Self {
        let initial = display_name
            .chars()
            .next()
            .or_else(|| username.chars().next())
            .unwrap_or('N');
        let tone = username.bytes().map(usize::from).sum::<usize>() % 5;
        Self {
            avatar_url,
            initial,
            tone,
            host,
            extension_properties,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStats {
    pub posts: i64,
    pub following: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<ShareMetadata>,
    pub user: Account,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bio_html: Option<super::note_html::HtmlBody>,
    #[serde(default)]
    pub relationship: Option<Relationship>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<ProfileStats>,
    pub notes: FeedPage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_notes: Vec<Note>,
    #[serde(
        default,
        skip_serializing_if = "super::mentions::MentionMedia::is_empty"
    )]
    pub mention_media: super::mentions::MentionMedia,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_fields: Vec<ProfileField>,
}
