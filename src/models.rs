mod media_blurhash;
pub(crate) use media_blurhash::valid_media_blurhash;
mod bookmark_folders;
pub use bookmark_folders::{BookmarkEdit, BookmarkFolder};
mod deck;
pub use deck::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth, SavedDeck};
pub(crate) mod federation_peers;
mod mentions;
mod monitoring;
pub use monitoring::{ConsumerSnapshot, QueueFailure, QueueFailurePage, QueueSnapshot};
mod note_html;
mod note_id;
pub use mentions::{inline_label, mention_handles, mention_logo_host, mention_parts, plain_label};
pub(crate) use mentions::reply_text_handles;
#[cfg(feature = "server")]
pub use mentions::{html_mention_logo_hosts, mfm_mention_logo_hosts};
#[cfg(feature = "server")]
pub(crate) use mentions::{reply_html_handles, reply_mfm_handles};
pub use note_html::{HtmlBlock, HtmlBody, HtmlInline, mention_acct};
#[cfg(feature = "server")]
pub use note_html::MentionTags;
pub use note_id::{note_db_id, note_path_id};
mod profile_fields;
#[cfg(feature = "server")]
pub use profile_fields::ProfileFieldPart;
pub use profile_fields::{
    ProfileField, ProfileFieldInput, ProfileFieldsEditor, PROFILE_FIELD_LENGTH,
    PROFILE_FIELD_LIMIT,
};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_SOFTWARE_URL: &str = "https://github.com/nyabia/nytailake";
pub const DEFAULT_DISPLAY_TIMEZONE: &str = "UTC";
pub(crate) const DEFAULT_SITE_SHORT_NAME: &str = "NyatiLake";
pub(crate) const SITE_ICON_UPLOAD_LIMIT: usize = 4 * 1024 * 1024;

fn default_software_url() -> String {
    DEFAULT_SOFTWARE_URL.to_owned()
}

fn default_display_timezone() -> String {
    DEFAULT_DISPLAY_TIMEZONE.to_owned()
}

fn default_site_short_name() -> String {
    DEFAULT_SITE_SHORT_NAME.to_owned()
}

pub(crate) fn display_site_short_name(value: Option<String>) -> String {
    value.filter(|value| !value.is_empty()).unwrap_or_else(default_site_short_name)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteInfo {
    pub name: String,
    /// Local display label, independent of the federated server name.
    #[serde(default = "default_site_short_name")]
    pub short_name: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    pub description: String,
    #[serde(default = "default_software_url")]
    pub software_url: String,
    pub has_rules: bool,
    pub has_terms: bool,
    pub has_privacy: bool,
    #[serde(default)]
    pub registration_open: bool,
    #[serde(default)]
    pub initial_setup: bool,
    #[serde(default = "default_display_timezone")]
    pub display_timezone: String,
}

impl Default for SiteInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            short_name: default_site_short_name(),
            icon_url: None,
            description: String::new(),
            software_url: default_software_url(),
            has_rules: false,
            has_terms: false,
            has_privacy: false,
            registration_open: false,
            initial_setup: false,
            display_timezone: default_display_timezone(),
        }
    }
}

pub const SERVER_RULE_LIMIT: usize = 64;
pub const SERVER_RULE_TEXT_LIMIT: usize = 300;
pub const SERVER_RULE_HINT_LIMIT: usize = 2000;
pub const SERVER_RULE_TOTAL_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRule {
    pub id: String,
    pub text: String,
    pub hint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRules {
    pub introduction: String,
    pub entries: Vec<ServerRule>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSettings {
    pub name: String,
    #[serde(default)]
    pub short_name: Option<String>,
    pub description: String,
    #[serde(default)]
    pub software_url: Option<String>,
    pub rules: String,
    #[serde(default)]
    pub rule_entries: Option<Vec<ServerRule>>,
    pub terms: String,
    pub privacy: String,
    #[serde(default)]
    pub registration_open: Option<bool>,
    pub default_media_quota_bytes: Option<i64>,
    #[serde(default)]
    pub display_timezone: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteSettingsGroup {
    General,
    Policies,
    Storage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountMediaQuota {
    Inherit,
    Unlimited,
    Bytes(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyKind {
    Rules,
    Terms,
    Privacy,
}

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
    value.as_str().filter(|text| !text.trim().is_empty() && !text.contains('\0') && text.chars().count() <= 256)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileImage {
    Avatar,
    Banner,
}

impl Account {
    pub fn handle(&self) -> String {
        match &self.host {
            Some(host) => format!("{}@{host}", self.username),
            None => self.username.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    #[default]
    Public,
    Home,
    Followers,
    Specified,
}

impl Visibility {
    pub fn supports_quotes(self) -> bool {
        matches!(self, Self::Public | Self::Home)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    #[default]
    Single,
    Deck,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTheme {
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSize {
    VerySmall,
    Small,
    #[default]
    Normal,
    Large,
    VeryLarge,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub theme: ColorTheme,
    #[serde(default)]
    pub font_size: FontSize,
    #[serde(default)]
    pub accent_color: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedKind {
    #[default]
    Home,
    Local,
    Social,
    Global,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    /// Full viewer URL for the image (or the media file for audio/video).
    pub url: String,
    /// Authorized same-origin download URL, independent of the viewer's storage URL.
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
        let initial = display_name.chars().next().or_else(|| username.chars().next()).unwrap_or('N');
        let tone = username.bytes().map(usize::from).sum::<usize>() % 5;
        Self { avatar_url, initial, tone, host, extension_properties }
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar: Option<AvatarSubject>,
    pub excerpt: String,
    /// A quoted warning is a label, not display-transformable body text.
    #[serde(default)]
    pub warning_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlBody>,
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
pub struct LinkCard {
    pub url: String,
    pub host: String,
    pub title: String,
    pub description: String,
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareMetadata {
    pub title: String,
    pub description: String,
    pub image: String,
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
    /// Same-origin logo source for each resolved mention handle whose peer has a
    /// cached site icon. Absent handles render without a logo.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mention_icons: BTreeMap<String, String>,
    pub cw: Option<String>,
    pub visibility: Visibility,
    pub created_at: String,
    #[serde(default)]
    pub edited: bool,
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_handle: Option<String>,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedPage {
    pub items: Vec<Note>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    #[default]
    Accounts,
    Notes,
}

pub(crate) const NOTE_SEARCH_URL_LIMIT: usize = 2048;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub accounts: Vec<Account>,
    pub notes: Vec<Note>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<ShareMetadata>,
    pub note: Note,
    pub parent: Option<Note>,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollDraft {
    pub choices: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
    pub expires_in_seconds: Option<i64>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<ShareMetadata>,
    pub user: Account,
    #[serde(default)]
    pub relationship: Option<Relationship>,
    pub notes: FeedPage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_notes: Vec<Note>,
    /// Same-origin logo source per peer domain mentioned in the bio.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mention_icons: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_fields: Vec<ProfileField>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    #[serde(default)]
    pub follow_pending: bool,
    #[serde(default)]
    pub target_locked: bool,
    pub following: bool,
    pub blocked: bool,
    pub blocked_by: bool,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowRequest {
    pub id: String,
    pub account: Account,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowRequestPage {
    pub items: Vec<FollowRequest>,
    pub next_cursor: Option<String>,
}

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
    Mfm { text: String, emojis: Vec<String> },
    Html(HtmlBody),
    Plain { text: String, emojis: Vec<EmojiOccurrence> },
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
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettings {
    #[serde(default)]
    pub follow_locked: bool,
    #[serde(default)]
    pub federation_enabled: bool,
    #[serde(default)]
    pub appearance: Appearance,
    pub account: Account,
    pub display_mode: DisplayMode,
    #[serde(default)]
    pub mobile_primary_feed: FeedKind,
    pub media_used_bytes: i64,
    pub media_quota_bytes: Option<i64>,
    pub max_upload_bytes: u64,
    /// `None` means "last used": the composer remembers the viewer's own last
    /// successfully published standalone scope. Fixed choices stay fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_visibility: Option<Visibility>,
}

#[cfg(feature = "server")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSettings {
    pub display_name: String,
    pub bio: String,
    pub display_mode: DisplayMode,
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

pub const EMOJI_CATEGORY_BATCH_LIMIT: usize = 200;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminMember {
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    pub is_bot: bool,
    pub is_suspended: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminMemberPage {
    pub members: Vec<AdminMember>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignupInvitation {
    pub id: String,
    pub max_uses: i32,
    pub used_count: i32,
    pub revoked: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignupInvitationPage {
    pub invitations: Vec<SignupInvitation>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedSignupInvitation {
    pub id: String,
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::{Note, SiteInfo, SiteSettings, DEFAULT_SOFTWARE_URL};
    use serde_json::{from_value, json, to_value};

    #[test]
    fn reads_existing_site_payloads_without_display_overrides() {
        let public = from_value::<SiteInfo>(json!({
            "name": "Lake", "description": "", "has_rules": false,
            "has_terms": false, "has_privacy": false
        }))
        .unwrap();
        assert_eq!(public.software_url, DEFAULT_SOFTWARE_URL);
        assert_eq!(public.short_name, "NyatiLake");
        assert_eq!(public.icon_url, None);
        assert_eq!(SiteInfo::default().software_url, DEFAULT_SOFTWARE_URL);

        let admin = from_value::<SiteSettings>(json!({
            "name": "Lake", "description": "", "rules": "", "terms": "",
            "privacy": "", "default_media_quota_bytes": null
        }))
        .unwrap();
        assert_eq!(admin.software_url, None);
        assert_eq!(admin.short_name, None);
    }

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

    #[test]
    fn older_settings_payloads_keep_the_last_used_scope() {
        let settings = from_value::<super::UserSettings>(json!({
            "follow_locked": false,
            "federation_enabled": true,
            "appearance": {},
            "account": {"id": "1", "username": "a", "display_name": "a", "bio": "", "is_admin": false, "following": false},
            "display_mode": "single",
            "media_used_bytes": 0,
            "media_quota_bytes": null,
            "max_upload_bytes": 1024
        }))
        .unwrap();
        assert_eq!(settings.default_visibility, None);
        assert_eq!(settings.mobile_primary_feed, super::FeedKind::Home);
        assert!(to_value(&settings).unwrap().get("default_visibility").is_none());

        let fixed = from_value::<super::UserSettings>(json!({
            "follow_locked": false,
            "federation_enabled": true,
            "appearance": {},
            "account": {"id": "1", "username": "a", "display_name": "a", "bio": "", "is_admin": false, "following": false},
            "display_mode": "single",
            "media_used_bytes": 0,
            "media_quota_bytes": null,
            "max_upload_bytes": 1024,
            "default_visibility": "followers",
            "mobile_primary_feed": "social"
        }))
        .unwrap();
        assert_eq!(fixed.default_visibility, Some(super::Visibility::Followers));
        assert_eq!(fixed.mobile_primary_feed, super::FeedKind::Social);
        assert_eq!(to_value(fixed).unwrap()["mobile_primary_feed"], "social");
    }
}
