mod admin;
pub(crate) use admin::emoji_review_route;
mod app {
    pub(super) mod live;
    pub(super) mod preferences;
    pub(super) mod session;
}
use app::preferences::PreferenceWrite;
use app::session::{SessionConnection, SessionView};
mod app_profile;
mod appearance;
mod areas;
mod bookmarks;
pub(crate) mod cat_display;
mod composer;
mod deck_order;
mod deck_widgets;
mod feed;
mod i18n;
pub(crate) mod image_crop;
mod image_crop_source;
mod legal;
mod note_navigation;
mod notices;
mod pages;
mod preview_url;
pub(crate) use note_navigation::{local_domain, profile_link};
pub(crate) use shared::{failed_image_src, EmojiText, Twemoji};
mod profile_header;
mod profile_pins;
pub(crate) use profile_header::profile_error_message;
mod reports;
mod revisions;
use revisions::RevisionPage;
mod public_note;
mod route_query;
mod search;
mod settings;
mod shared;
pub(crate) mod site_icon;
mod time;
pub(crate) mod youtube;

use crate::api;
use crate::models::{
    account::Account,
    compose::{QuoteComposerSettings, RedraftSeed},
    feed::FeedKind,
    note::{Note, Visibility},
    note_id::{app_db_id, app_path_id},
    preferences::{Appearance, DisplayMode},
};
use areas::*;
use composer::publishing::PublicationOrigin;
use dioxus::prelude::*;
use legal::PolicyLayout;
pub use settings::SettingsSection;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
};

pub(crate) const PWA: Asset = asset!("/assets/pwa", AssetOptions::folder());
const TAILWIND: Asset = asset!("/assets/tailwind.css");
const STYLES: Asset = asset!("/assets/app.css");
const EXTENSION_AVATAR: Asset = asset!("/assets/extension-avatar.css");
/// Served inside the attachment-editor broker page; declared here so the
/// client build emits it even though only server code renders the page.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) const ATTACHMENT_EDITOR_BRIDGE: Asset = asset!(
    "/assets/attachment-editor.js",
    AssetOptions::js().with_minify(false)
);

// Dioxus 0.7.10 decodes the whole query before FromQuery, losing the distinction
// between separators and escaped data. Keep its path matching and rendering.
macro_rules! app_routes {
    ($( $variant:ident { $($field:ident: $ty:ty),* } ),* $(,)?) => {
        #[derive(Debug, Clone, PartialEq)]
        pub enum Route {
            $( $variant { $($field: $ty),* }, )*
        }

        impl From<DioxusRoute> for Route {
            fn from(route: DioxusRoute) -> Self {
                match route {
                    $( DioxusRoute::$variant { $($field),* } => Self::$variant { $($field),* }, )*
                }
            }
        }

        impl From<&Route> for DioxusRoute {
            fn from(route: &Route) -> Self {
                match route {
                    $( Route::$variant { $($field),* } => Self::$variant { $($field: $field.clone()),* }, )*
                }
            }
        }
    };
}

app_routes! {
    Timeline {},
    Notifications {},
    Widgets {},
    AppNote { id: String },
    SearchPage { query: search::SearchQuery },
    Bookmarks {},
    BookmarkFolder { folder_id: String },
    AppProfile { username: String },
    Settings { section: SettingsSection },
    Admin { query: admin::AdminQuery },
    AdminSection { section: admin::AdminSection },
    Landing {},
    Signup {},
    Login {},
    PasswordRecovery {},
    Rules {},
    Terms {},
    Privacy {},
    RevisionPage { id: String, before: Option<i32> },
    NotePage { id: String },
    ProfilePage { username: String },
    NotFound { segments: Vec<String> },
}

impl std::str::FromStr for Route {
    type Err = String;

    fn from_str(address: &str) -> Result<Self, Self::Err> {
        let url = address.split_once('#').map_or(address, |(url, _)| url);
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        let route = path
            .parse::<DioxusRoute>()
            .map_err(|error| error.to_string())?;
        Ok(match route {
            DioxusRoute::SearchPage { .. } => Self::SearchPage {
                query: query.into(),
            },
            DioxusRoute::Admin { .. } => Self::Admin {
                query: query.into(),
            },
            DioxusRoute::AppNote { id } => Self::AppNote {
                id: app_db_id(id.into()).into_owned(),
            },
            DioxusRoute::BookmarkFolder { folder_id } => Self::BookmarkFolder {
                folder_id: app_db_id(folder_id.into()).into_owned(),
            },
            DioxusRoute::RevisionPage { id, .. } => Self::RevisionPage {
                id,
                before: route_query::pairs(query)
                    .find(|(key, _)| key == "before")
                    .and_then(|(_, value)| value.parse().ok()),
            },
            route => route.into(),
        })
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let route = match self {
            Self::AppNote { id } => DioxusRoute::AppNote {
                id: app_path_id(id).into_owned(),
            },
            Self::BookmarkFolder { folder_id } => DioxusRoute::BookmarkFolder {
                folder_id: app_path_id(folder_id).into_owned(),
            },
            Self::RevisionPage { id, before: None } => {
                return write!(f, "{}/history", DioxusRoute::NotePage { id: id.clone() });
            }
            _ => DioxusRoute::from(self),
        };
        std::fmt::Display::fmt(&route, f)
    }
}

impl Routable for Route {
    const SITE_MAP: &'static [dioxus_router::SiteMapSegment] = DioxusRoute::SITE_MAP;

    fn render(&self, level: usize) -> Element {
        DioxusRoute::from(self).render(level)
    }
}

use generated_routes::DioxusRoute;

#[expect(
    unreachable_code,
    reason = "Dioxus 0.7.10 wraps String route segments' Infallible parse error in map_err"
)]
mod generated_routes {
    use super::*;

    #[derive(Clone, Routable)]
    pub(super) enum DioxusRoute {
        #[layout(PrivateLayout)]
        #[layout(AppLayout)]
        #[route("/app")]
        Timeline {},
        #[route("/app/notifications")]
        Notifications {},
        #[route("/app/widgets", Timeline)]
        Widgets {},
        #[route("/app/note/:id")]
        AppNote { id: String },
        #[route("/search?:..query")]
        SearchPage { query: search::SearchQuery },
        #[route("/bookmarks")]
        Bookmarks {},
        #[route("/bookmarks/:folder_id")]
        BookmarkFolder { folder_id: String },
        #[route("/app/profile/:username")]
        AppProfile { username: String },
        #[end_layout]
        #[route("/settings/:..section")]
        Settings { section: SettingsSection },
        #[route("/admin?:..query")]
        Admin { query: admin::AdminQuery },
        #[route("/admin/:section")]
        AdminSection { section: admin::AdminSection },
        #[end_layout]
        #[layout(PublicLayout)]
        #[route("/")]
        Landing {},
        #[route("/signup")]
        Signup {},
        #[route("/login")]
        Login {},
        #[route("/forgot-password")]
        PasswordRecovery {},
        #[layout(PolicyLayout)]
        #[route("/rules")]
        Rules {},
        #[route("/terms")]
        Terms {},
        #[route("/privacy")]
        Privacy {},
        #[end_layout]
        #[route("/notes/:id/history?:before")]
        RevisionPage { id: String, before: Option<i32> },
        #[route("/notes/:id")]
        NotePage { id: String },
        #[route("/users/:username")]
        ProfilePage { username: String },
        #[route("/:..segments")]
        NotFound { segments: Vec<String> },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionStatus {
    Checking,
    Ready,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    Unavailable,
}

#[derive(Default)]
enum QuoteSettingsLoad {
    #[default]
    Unloaded,
    Loading {
        cached: Option<QuoteComposerSettings>,
        retrying: bool,
    },
    Ready(QuoteComposerSettings),
    Failed(Option<QuoteComposerSettings>),
}

impl QuoteSettingsLoad {
    fn cached(&self) -> Option<&QuoteComposerSettings> {
        match self {
            Self::Unloaded => None,
            Self::Loading { cached, .. } | Self::Failed(cached) => cached.as_ref(),
            Self::Ready(settings) => Some(settings),
        }
    }

    fn ready(&self) -> Option<&QuoteComposerSettings> {
        match self {
            Self::Ready(settings) => Some(settings),
            _ => None,
        }
    }

    fn pending(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    fn failed(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Loading { retrying: true, .. })
    }

    fn complete(&self, result: Result<QuoteComposerSettings, ServerFnError>) -> Self {
        match result {
            Ok(mut settings) => {
                settings.notice_dismissed |= self
                    .cached()
                    .is_some_and(|previous| previous.notice_dismissed);
                Self::Ready(settings)
            }
            Err(_) => Self::Failed(self.cached().cloned()),
        }
    }
}

const RECENT_NOTE_DELETIONS: usize = 200;

#[derive(Default)]
struct DeletedNotes {
    // A bounded recent set plus older IDs still referenced by mounted snapshots.
    ids: HashSet<Rc<str>>,
    recent: VecDeque<Rc<str>>,
}

impl DeletedNotes {
    fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn remember(&mut self, id: &str, mounted: &HashMap<String, usize>) {
        if self.contains(id) {
            return;
        }
        let id: Rc<str> = id.into();
        self.ids.insert(id.clone());
        self.recent.push_back(id);
        if self.recent.len() > RECENT_NOTE_DELETIONS {
            let oldest = self.recent.pop_front().unwrap();
            if !mounted.contains_key(oldest.as_ref()) {
                self.ids.remove(&oldest);
            }
        }
    }

    fn is_pinned(&self, id: &str) -> bool {
        self.contains(id) && !self.recent.iter().any(|recent| recent.as_ref() == id)
    }
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub interactive: Signal<bool>,
    pub account: Signal<Option<Account>>,
    session_status: Signal<SessionStatus>,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    display: cat_display::Session,
    pub viewer_revision: Signal<u64>,
    pub revision: Signal<u64>,
    profile_pins_revision: Signal<u64>,
    pub incoming: Signal<u64>,
    extension_revision: Signal<u64>,
    pub home_incoming: Signal<u64>,
    pub local_incoming: Signal<u64>,
    global_incoming: Signal<u64>,
    pub notifications_incoming: Signal<u64>,
    unread_notifications: Signal<bool>,
    pub follow_requests_incoming: Signal<u64>,
    federation_enabled: Signal<bool>,
    follow_locked: Signal<bool>,
    follow_locked_write: PreferenceWrite,
    pub visible_notes: Signal<HashMap<String, usize>>,
    mounted_note_snapshots: Signal<HashMap<String, usize>>,
    pub mode: Signal<DisplayMode>,
    mode_write: PreferenceWrite,
    pub mobile_primary_feed: Signal<FeedKind>,
    mobile_primary_feed_write: PreferenceWrite,
    pub appearance: Signal<Appearance>,
    appearance_write: PreferenceWrite,
    /// The viewer's fixed default composer scope; `None` means "last used".
    pub default_visibility: Signal<Option<Visibility>>,
    default_visibility_ready: Signal<bool>,
    default_visibility_write: PreferenceWrite,
    last_published: Signal<Option<Visibility>>,
    quote_settings: Signal<QuoteSettingsLoad>,
    quote_settings_epoch: Signal<u64>,
    notices: Signal<notices::NoticeState>,
    quote_notice_saving: Signal<bool>,
    quote_notice_error: Signal<bool>,
    pub sidebar_expanded: Signal<Option<bool>>,
    pub composer_open: Signal<bool>,
    composer_origin: Signal<Option<PublicationOrigin>>,
    composer_preview: Signal<Option<bool>>,
    pub composer_parent: Signal<Option<Note>>,
    reply_drafts: Signal<HashMap<String, composer::DraftValues>>,
    reply_draft_target: Signal<Option<String>>,
    reply_draft: composer::DraftState,
    pub composer_trigger: Signal<Option<std::rc::Rc<MountedData>>>,
    pub composer_draft: composer::DraftState,
    composer_edit: Signal<Option<String>>,
    edit_sessions: Signal<HashMap<String, composer::EditSession>>,
    publications: Signal<Vec<composer::publishing::Publication>>,
    publish_feeds: Signal<Vec<composer::publishing::FeedHead>>,
    /// Open redraft of the viewer's own note, kept across dialog close.
    pub redraft: Signal<Option<composer::RedraftSession>>,
    /// Whether the composer currently shows the redraft draft instead of the
    /// ordinary new-note draft. The two drafts never overwrite each other.
    pub composer_redraft: Signal<bool>,
    pub redraft_draft: composer::DraftState,
    /// Redraft sessions and their unsent writing per original, preserved when
    /// switching notes so no draft is silently overwritten.
    redraft_saved: Signal<HashMap<String, (composer::RedraftSession, composer::DraftValues)>>,
    /// Last successful early deletion receipt, used to avoid a second prompt.
    redraft_deleted: Signal<Option<(String, String)>>,
    emoji_catalog: Signal<shared::EmojiCatalogCache>,
    pub max_upload_bytes: Signal<u64>,
    pub live: Signal<String>,
    pub changed_notes: Signal<HashMap<String, Note>>,
    pub note_version: Signal<u64>,
    pub bookmark_revision: Signal<u64>,
    bookmark_page: Signal<Option<bookmarks::MountedPage>>,
    bookmark_actions: bookmarks::actions::Actions,
    deleted_notes: Signal<DeletedNotes>,
}

impl AppState {
    fn set_account(mut self, account: Option<Account>) {
        let viewer_changed = self.account.peek().as_ref().map(|user| &user.id)
            != account.as_ref().map(|user| &user.id);
        let role_changed = self
            .account
            .peek()
            .as_ref()
            .is_some_and(|user| user.is_admin)
            != account.as_ref().is_some_and(|user| user.is_admin);
        if viewer_changed || role_changed {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            self.display.invalidate();
            self.viewer_revision += 1;
            self.bookmark_actions.clear();
            self.quote_notice_saving.set(false);
            self.changed_notes.write().clear();
            self.deleted_notes.set(DeletedNotes::default());
            if viewer_changed {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                appearance::apply_account_background(None);
                self.unread_notifications.set(false);
                self.clear_publications();
                self.reset_preferences();
                self.quote_settings.set(QuoteSettingsLoad::Unloaded);
                self.quote_settings_epoch += 1;
                self.quote_notice_error.set(false);
                self.notices.set(notices::NoticeState::default());

                self.last_published.set(
                    account
                        .as_ref()
                        .and_then(|user| composer::last_scope(&user.id)),
                );
                self.composer_draft.clear();
                self.reply_draft.clear();
                self.reply_draft_target.set(None);
                self.reply_drafts.write().clear();
                self.composer_edit.set(None);
                self.edit_sessions.write().clear();

                self.redraft.set(None);
                self.composer_redraft.set(false);
                self.redraft_draft.clear();
                self.redraft_saved.write().clear();
                self.redraft_deleted.set(None);
                self.composer_parent.set(None);
                self.composer_origin.set(None);
                self.composer_trigger.set(None);
                self.composer_open.set(false);
            }
        }
        if *self.account.peek() != account {
            self.account.set(account);
        }
        if *self.session_status.peek() != SessionStatus::Ready {
            self.session_status.set(SessionStatus::Ready);
        }
    }

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    fn expire_session(self, viewer_revision: u64, error: &ServerFnError) -> bool {
        let unauthorized = match error {
            ServerFnError::ServerError { code, .. } => *code == 401,
            ServerFnError::Request(error) => error.status_code() == Some(401),
            _ => false,
        };
        if unauthorized && *self.viewer_revision.peek() == viewer_revision {
            self.set_account(None);
            return true;
        }
        false
    }
    fn refresh_quote_settings(self) {
        if self.account.peek().is_none() {
            return;
        }
        let cached = self.quote_settings.peek().cached().cloned();
        self.load_quote_settings(cached);
    }

    fn load_quote_settings(mut self, cached: Option<QuoteComposerSettings>) {
        let retrying = self.quote_settings.peek().failed();
        self.quote_settings_epoch += 1;
        self.quote_settings
            .set(QuoteSettingsLoad::Loading { cached, retrying });
        let epoch = *self.quote_settings_epoch.peek();
        let viewer = *self.viewer_revision.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::notes::quote_composer_settings().await;
            if *self.viewer_revision.peek() != viewer || *self.quote_settings_epoch.peek() != epoch
            {
                return;
            }
            let next = self.quote_settings.peek().complete(result);
            self.quote_settings.set(next);
        });
    }

    fn dismiss_quote_notice(mut self) {
        if *self.quote_notice_saving.peek() || self.account.peek().is_none() {
            return;
        }
        self.quote_notice_saving.set(true);
        self.quote_notice_error.set(false);
        let viewer = *self.viewer_revision.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::notes::dismiss_quote_notice().await;
            if *self.viewer_revision.peek() != viewer {
                return;
            }
            self.quote_notice_saving.set(false);
            match result {
                Ok(()) => {
                    let allow_quotes = self
                        .quote_settings
                        .peek()
                        .cached()
                        .is_none_or(|settings| settings.allow_quotes);
                    self.load_quote_settings(Some(QuoteComposerSettings {
                        allow_quotes,
                        notice_dismissed: true,
                    }));
                }
                Err(_) => self.quote_notice_error.set(true),
            }
        });
    }

    fn set_default_visibility(mut self, value: Option<Visibility>) {
        let was_ready = *self.default_visibility_ready.peek();
        if was_ready && *self.default_visibility.peek() == value {
            return;
        }
        self.default_visibility.set(value);
        self.default_visibility_ready.set(true);
        self.sync_standalone_default(!was_ready);
    }

    fn fresh_visibility(self) -> Option<Visibility> {
        (self.default_visibility_ready)().then(|| {
            (self.default_visibility)()
                .or_else(|| (self.last_published)())
                .unwrap_or_default()
        })
    }

    fn sync_standalone_default(self, bootstrap: bool) {
        if let Some(scope) = self.fresh_visibility() {
            self.composer_draft.adopt_default(scope, bootstrap);
        }
    }

    fn refresh_recent_scope(mut self) {
        let Some(scope) = self
            .account
            .peek()
            .as_ref()
            .and_then(|account| composer::last_scope(&account.id))
        else {
            return;
        };
        if *self.last_published.peek() != Some(scope) {
            self.last_published.set(Some(scope));
        }
    }

    fn record_standalone_scope(mut self, account_id: &str, visibility: Visibility) {
        composer::store_scope(account_id, visibility);
        if self
            .account
            .peek()
            .as_ref()
            .is_some_and(|account| account.id == account_id)
        {
            self.last_published.set(Some(visibility));
        }
    }

    fn open_composer(
        mut self,
        parent: Option<Note>,
        trigger: Option<std::rc::Rc<MountedData>>,
        origin: PublicationOrigin,
    ) {
        if (self.composer_open)() && !(self.composer_redraft)() {
            return;
        }
        self.suspend_edit();
        if parent.is_none() {
            self.refresh_recent_scope();
            self.sync_standalone_default(false);
        }
        // Switching from a redraft to an ordinary reply/new note keeps both
        // drafts: the redraft session and its signals stay intact, only the
        // view switches back to the ordinary draft.
        self.composer_redraft.set(false);
        if let Some(note) = &parent {
            let previous = self.reply_draft_target.peek().clone();
            if previous.as_deref() != Some(note.id.as_str()) {
                let mut drafts = self.reply_drafts.write();
                if let Some(previous) = previous {
                    let draft = self.reply_draft.snapshot();
                    if draft.has_content() {
                        drafts.insert(previous, draft);
                    }
                }
                if let Some(account) = self.account.peek().as_ref() {
                    self.reply_draft
                        .load_reply(drafts.remove(&note.id), note, account);
                }
                self.reply_draft_target.set(Some(note.id.clone()));
            }
        }
        self.composer_parent.set(parent);
        self.composer_origin.set(Some(origin));
        self.composer_trigger.set(trigger);
        self.composer_open.set(true);
    }

    /// Starts (or resumes) a redraft of one of the viewer's own notes. An
    /// existing redraft of another note is kept: the caller must not silently
    /// overwrite unsent writing, and only the note currently being edited is
    /// allowed to reuse the composer.
    fn open_redraft(
        mut self,
        note: Note,
        trigger: Option<std::rc::Rc<MountedData>>,
        origin: PublicationOrigin,
    ) {
        if self.has_queued_redraft(&note.id) {
            return;
        }
        self.suspend_edit();
        let same = self
            .redraft
            .peek()
            .as_ref()
            .is_some_and(|session| session.original.id == note.id);
        // A reply draft the composer is currently showing must be stored before
        // the view switches to the redraft, otherwise it would be dropped.
        if let Some(previous) = self.reply_draft_target.peek().clone() {
            let draft = self.reply_draft.snapshot();
            if draft.has_content() {
                self.reply_drafts.write().insert(previous, draft);
            }
        }
        self.composer_parent.set(None);
        self.reply_draft_target.set(None);
        if !same {
            self.composer_redraft.set(false);
            // A redraft that is currently hidden behind an ordinary reply draft
            // still holds the latest writing; store it before switching.
            if let Some(live) = self.redraft.peek().as_ref().cloned() {
                let draft = self.redraft_draft.snapshot();
                self.redraft_saved
                    .write()
                    .insert(live.original.id.clone(), (live, draft));
            }
            let owner = self
                .account
                .peek()
                .as_ref()
                .map(|account| account.id.clone());
            let stored = self.redraft_saved.write().remove(&note.id);
            let mut draft = self.redraft_draft;
            draft.redraft.set(true);
            let (mut session, fresh) = match stored {
                Some((session, values)) => {
                    draft.load(Some(values), session.original.visibility, owner);
                    (session, false)
                }
                None => {
                    draft.load(None, note.visibility, owner);
                    (
                        composer::RedraftSession {
                            original: note,
                            seed: None,
                            loading: true,
                            error: None,
                            deleted: false,
                            deleting: false,
                            delete_error: None,
                            stale_seed: false,
                        },
                        true,
                    )
                }
            };
            // A fresh session must fetch even though it starts in the loading
            // state; a stored session refetches after a failed attempt or when
            // the server reported that the original changed elsewhere.
            let stale = session.seed.is_some() && session.stale_seed;
            let fetch = fresh || stale || (session.seed.is_none() && !session.loading);
            if fetch && !fresh {
                // Disable the fields again until the new seed lands; a stale
                // refresh keeps the existing writing.
                session.loading = true;
                session.error = None;
            }
            let original_id = session.original.id.clone();
            self.redraft.set(Some(session));
            if fetch {
                self.fetch_redraft(original_id);
            }
        } else {
            let stale = self
                .redraft
                .peek()
                .as_ref()
                .is_some_and(|session| session.seed.is_some() && session.stale_seed);
            let retry = self
                .redraft
                .peek()
                .as_ref()
                .is_some_and(|session| session.seed.is_none() && !session.loading);
            if stale {
                self.refresh_redraft_seed();
            } else if retry {
                self.retry_redraft();
            }
        }
        self.composer_redraft.set(true);
        self.composer_origin.set(Some(origin));
        self.composer_trigger.set(trigger);
        self.composer_open.set(true);
    }

    /// Closing the dialog keeps the session, seed request id, and unsent
    /// writing, so reopening the same note resumes exactly where it stopped.
    pub fn close_redraft(self) {
        self.close_composer();
    }

    pub fn finish_redraft(mut self, original_id: &str) {
        self.redraft_saved.write().remove(original_id);
        // A publish can finish after the viewer switched to another note's
        // redraft; only clear the live draft when it is the replaced one.
        let current = self
            .redraft
            .peek()
            .as_ref()
            .is_some_and(|session| session.original.id == original_id);
        let showing_redraft = (self.composer_redraft)();
        if current {
            self.redraft.set(None);
            self.composer_redraft.set(false);
            self.redraft_draft.clear();
            // If the viewer already switched to an ordinary reply while this
            // publish was in flight, that view owns parent/target now.
            if showing_redraft {
                self.composer_parent.set(None);
                self.reply_draft_target.set(None);
            }
        }
        // Clear the early-deletion receipt for the replaced note; a receipt
        // belonging to another note is left alone.
        if self
            .redraft_deleted
            .peek()
            .as_ref()
            .is_some_and(|(id, _)| id == original_id)
        {
            self.redraft_deleted.set(None);
        }
    }

    /// Fetches the seed outside the composer's scope so closing the dialog
    /// (which unmounts it on public/detail layouts) cannot strand it loading.
    fn fetch_redraft(self, original_id: String) {
        dioxus::core::spawn_forever(async move {
            match crate::api::notes::redraft_seed(original_id.clone()).await {
                Ok(seed) => self.apply_redraft_seed(&original_id, seed),
                Err(err) => {
                    self.fail_redraft_seed(&original_id, format!("원글을 불러오지 못했어요. {err}"))
                }
            }
        });
    }

    pub fn apply_redraft_seed(mut self, original_id: &str, seed: RedraftSeed) {
        let owner = self
            .account
            .peek()
            .as_ref()
            .map(|account| account.id.clone());
        let visibility = seed.input.visibility;
        let current = self
            .redraft
            .peek()
            .as_ref()
            .is_some_and(|session| session.original.id == original_id);
        if current {
            let seeded = self
                .redraft
                .peek()
                .as_ref()
                .is_some_and(|session| session.seed.is_some());
            if seeded {
                let refreshing = self
                    .redraft
                    .peek()
                    .as_ref()
                    .is_some_and(|session| session.loading);
                if !refreshing {
                    return;
                }
                // Revision conflict refresh: adopt the new receipt while
                // keeping everything the writer already typed.
                let request_id = seed.input.request_id.clone();
                let old = self
                    .redraft
                    .peek()
                    .as_ref()
                    .and_then(|session| session.seed.as_ref())
                    .map(|seed| (seed.input.visibility, seed.input.allow_quotes));
                let mut draft = self.redraft_draft;
                draft.redraft.set(true);
                draft.request_id.set(Some(request_id));
                if let Some((old_visibility, old_allow_quotes)) = old {
                    if *draft.visibility.peek() == old_visibility {
                        draft.visibility.set(seed.input.visibility);
                    }
                    if !*draft.allow_quotes_chosen.peek()
                        && *draft.allow_quotes.peek() == old_allow_quotes
                    {
                        draft.allow_quotes.set(seed.input.allow_quotes);
                    }
                }
                self.redraft.with_mut(|session| {
                    if let Some(session) = session.as_mut() {
                        session.original.visibility = seed.input.visibility;
                        session.seed = Some(seed);
                        session.loading = false;
                        session.error = None;
                        session.stale_seed = false;
                    }
                });
                return;
            }
            let mut draft = self.redraft_draft;
            draft.redraft.set(true);
            draft.load(
                Some(composer::DraftValues::from_seed(&seed)),
                visibility,
                owner,
            );
            self.redraft.with_mut(|session| {
                if let Some(session) = session.as_mut() {
                    session.seed = Some(seed);
                    session.loading = false;
                    session.error = None;
                    session.stale_seed = false;
                }
            });
            return;
        }
        // While a seed loads the fields are disabled, so replacing the stored
        // values with the seed cannot drop user edits.
        if let Some((session, stored)) = self.redraft_saved.write().get_mut(original_id) {
            if session.seed.is_none() {
                *stored = composer::DraftValues::from_seed(&seed);
                session.seed = Some(seed);
                session.loading = false;
                session.error = None;
                session.stale_seed = false;
            } else if session.loading {
                // Revision conflict refresh: keep the stored writing, adopt
                // the fresh receipt and any seed value the writer never changed.
                if let Some(old) = session.seed.as_ref() {
                    stored.adopt_seed_metadata(
                        old.input.visibility,
                        old.input.allow_quotes,
                        seed.input.visibility,
                        seed.input.allow_quotes,
                    );
                }
                stored.adopt_request_id(seed.input.request_id.clone());
                session.original.visibility = seed.input.visibility;
                session.seed = Some(seed);
                session.loading = false;
                session.error = None;
                session.stale_seed = false;
            }
        }
    }

    fn update_redraft(mut self, id: &str, update: impl FnOnce(&mut composer::RedraftSession)) {
        if let Some(session) = self
            .redraft
            .write()
            .as_mut()
            .filter(|s| s.original.id == id)
        {
            update(session);
        } else if let Some((session, _)) = self.redraft_saved.write().get_mut(id) {
            update(session);
        }
    }

    pub fn fail_redraft_seed(self, original_id: &str, message: String) {
        self.update_redraft(original_id, |session| {
            if session.loading {
                session.loading = false;
                session.error = Some(message);
            }
        });
    }

    pub fn retry_redraft(mut self) {
        let original_id = self
            .redraft
            .peek()
            .as_ref()
            .map(|session| session.original.id.clone());
        // A refresh retries in place: the existing seed and writing stay until
        // the new seed lands, so the fields are disabled only by `loading`.
        self.redraft.with_mut(|session| {
            if let Some(session) = session.as_mut() {
                session.loading = true;
                session.error = None;
            }
        });
        if let Some(original_id) = original_id {
            self.fetch_redraft(original_id);
        }
    }

    pub fn begin_redraft_delete(self, original_id: &str) {
        self.update_redraft(original_id, |session| {
            session.deleting = true;
            session.delete_error = None;
        });
    }

    pub fn fail_redraft_delete(self, original_id: &str, message: String) {
        self.update_redraft(original_id, |session| {
            session.deleting = false;
            session.delete_error = Some(message);
        });
    }

    pub fn mark_redraft_stale(mut self, original_id: &str) {
        self.redraft.with_mut(|session| {
            if let Some(session) = session.as_mut() {
                if session.original.id == original_id {
                    session.stale_seed = true;
                }
            }
        });
        if let Some((session, _)) = self.redraft_saved.write().get_mut(original_id) {
            session.stale_seed = true;
        }
    }

    /// Refetches a stale seed for the live session while keeping the draft.
    fn refresh_redraft_seed(mut self) {
        let original_id = self
            .redraft
            .peek()
            .as_ref()
            .map(|session| session.original.id.clone());
        self.redraft.with_mut(|session| {
            if let Some(session) = session.as_mut() {
                session.loading = true;
                session.error = None;
            }
        });
        if let Some(original_id) = original_id {
            self.fetch_redraft(original_id);
        }
    }

    pub fn mark_redraft_deleted(mut self, original_id: &str, request_id: &str) {
        if self
            .redraft
            .peek()
            .as_ref()
            .is_some_and(|session| session.original.id == original_id)
        {
            self.redraft.with_mut(|session| {
                if let Some(session) = session.as_mut() {
                    session.deleted = true;
                    session.deleting = false;
                    session.delete_error = None;
                }
            });
        }
        // A composer unmounted by public/detail navigation keeps its session in
        // the saved map; the deletion receipt must travel with it.
        if let Some((session, _)) = self.redraft_saved.write().get_mut(original_id) {
            if session.request_id() == Some(request_id) {
                session.deleted = true;
                session.deleting = false;
                session.delete_error = None;
            }
        }
        self.redraft_deleted
            .set(Some((original_id.to_owned(), request_id.to_owned())));
        self.notes_deleted([original_id]);
    }

    pub fn redraft_already_deleted(&self, original_id: &str, request_id: &str) -> bool {
        self.redraft_deleted
            .peek()
            .as_ref()
            .is_some_and(|(id, request)| id == original_id && request == request_id)
    }

    pub fn close_composer(mut self) {
        self.composer_open.set(false);
        self.composer_origin.set(None);
        self.suspend_edit();
        if let Some(trigger) = self.composer_trigger.peek().clone() {
            dioxus::core::spawn_forever(async move {
                #[cfg(feature = "web")]
                gloo_timers::future::TimeoutFuture::new(0).await;
                let _ = trigger.set_focus(true).await;
            });
        }
    }

    pub fn feed_version(self, kind: FeedKind) -> (u64, u64) {
        let head = match kind {
            FeedKind::Home => (self.home_incoming)(),
            FeedKind::Local => (self.local_incoming)(),
            FeedKind::Social => (self.home_incoming)().wrapping_add((self.local_incoming)()),
            FeedKind::Global => (self.global_incoming)(),
        };
        ((self.revision)().wrapping_add((self.incoming)()), head)
    }

    pub fn refresh(mut self) {
        self.revision += 1;
    }

    pub fn set_bookmarked(mut self, note: Note, saved: bool) {
        let mut note = self
            .changed_notes
            .peek()
            .get(&note.id)
            .cloned()
            .unwrap_or(note);
        note.bookmarked = saved;
        self.note_changed(note);
        self.bookmark_revision += 1;
    }

    fn pin_note_snapshot(mut self, id: &str) {
        let mut mounted = self.mounted_note_snapshots.write();
        if let Some(count) = mounted.get_mut(id) {
            *count += 1;
        } else {
            mounted.insert(id.to_owned(), 1);
        }
    }

    fn unpin_note_snapshot(mut self, id: &str) {
        let mut mounted = self.mounted_note_snapshots.write();
        if let Some(count) = mounted.get_mut(id) {
            *count -= 1;
            if *count == 0 {
                mounted.remove(id);
                if self.deleted_notes.peek().is_pinned(id) {
                    self.deleted_notes.write().ids.remove(id);
                }
            }
        }
    }

    fn notes_deleted(mut self, ids: impl IntoIterator<Item = impl AsRef<str>>) {
        let mut ids = ids.into_iter().peekable();
        if ids.peek().is_none() {
            return;
        }
        let mounted = self.mounted_note_snapshots.peek();
        let mut changed = self.changed_notes.write();
        let mut deleted = self.deleted_notes.write();
        for id in ids {
            let id = id.as_ref();
            changed.remove(id);
            deleted.remember(id, &mounted);
        }
    }

    pub fn note_changed(mut self, note: Note) {
        if self.deleted_notes.peek().contains(&note.id)
            || self.changed_notes.peek().get(&note.id) == Some(&note)
        {
            return;
        }
        self.note_version += 1;
        let mut changed = self.changed_notes.write();
        if changed.len() >= 200 && !changed.contains_key(&note.id) {
            // Mounted cards and previews can keep their original snapshots after an edit.
            let mounted = self.mounted_note_snapshots.peek();
            let visible = self.visible_notes.peek();
            changed.retain(|id, _| mounted.contains_key(id) || visible.contains_key(id));
        }
        changed.insert(note.id.clone(), note);
    }
}

#[cfg(test)]
mod note_deletion_tests {
    use super::*;

    #[test]
    fn recent_deletion_churn_preserves_mounted_notes_and_previews() {
        let mounted = HashMap::from([("open-note".to_owned(), 1), ("quoted-note".to_owned(), 2)]);
        let mut deleted = DeletedNotes::default();
        for id in mounted.keys().map(String::as_str).chain(["closed-note"]) {
            deleted.remember(id, &mounted);
        }
        for index in 0..RECENT_NOTE_DELETIONS + 1 {
            deleted.remember(&format!("deleted-{index}"), &mounted);
        }

        assert!(deleted.contains("open-note"));
        assert!(deleted.contains("quoted-note"));
        assert!(deleted.contains(&format!("deleted-{RECENT_NOTE_DELETIONS}")));
        assert!(!deleted.contains("closed-note"));
        assert!(!deleted.contains("deleted-0"));
    }
}

const DEFAULT_UPLOAD_BYTES: u64 = 12 * 1024 * 1024;

#[component]
pub fn App() -> Element {
    shared::use_note_header_context();
    note_navigation::use_note_history();
    let initial = use_server_future(SessionView::initial)?;
    let snapshot = initial().unwrap_or(Err(()));
    let recover_session = snapshot.is_err();
    let session = snapshot.ok().flatten();

    let initial_site = use_server_future(crate::api::site::site_info)?;
    use_context_provider(move || Signal::new(initial_site.peek().clone()));
    let initial_avatars = use_server_future(cat_display::initial_avatar_catalog)?;
    use_context_provider(move || cat_display::AvatarCatalog(initial_avatars));
    let mut interactive = use_signal(|| false);
    use_effect(move || interactive.set(true));
    let initial_appearance = session
        .as_ref()
        .map(|s| s.appearance.clone())
        .unwrap_or_default();
    let initial_palette = appearance::palette_style(&initial_appearance);
    let state_appearance = initial_appearance.clone();

    use_context_provider(move || AppState {
        interactive,
        account: Signal::new(session.as_ref().map(|s| s.account.clone())),
        session_status: Signal::new(if recover_session {
            SessionStatus::Checking
        } else {
            SessionStatus::Ready
        }),
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        display: cat_display::Session::new(),
        viewer_revision: Signal::new(0),
        revision: Signal::new(0),
        profile_pins_revision: Signal::new(0),
        extension_revision: Signal::new(0),

        incoming: Signal::new(0),
        home_incoming: Signal::new(0),
        local_incoming: Signal::new(0),
        global_incoming: Signal::new(0),
        notifications_incoming: Signal::new(0),
        unread_notifications: Signal::new(session.as_ref().is_some_and(|s| s.unread_notifications)),
        follow_requests_incoming: Signal::new(0),
        federation_enabled: Signal::new(session.as_ref().is_some_and(|s| s.federation_enabled)),
        follow_locked: Signal::new(false),
        follow_locked_write: PreferenceWrite::new(),

        visible_notes: Signal::new(HashMap::new()),
        mounted_note_snapshots: Signal::new(HashMap::new()),
        mode: Signal::new(session.as_ref().map(|s| s.display_mode).unwrap_or_default()),
        mode_write: PreferenceWrite::new(),
        mobile_primary_feed: Signal::new(
            session
                .as_ref()
                .map(|s| s.mobile_primary_feed)
                .unwrap_or_default(),
        ),
        mobile_primary_feed_write: PreferenceWrite::new(),
        appearance: Signal::new(state_appearance.clone()),
        appearance_write: PreferenceWrite::new(),
        default_visibility: Signal::new(session.as_ref().and_then(|s| s.default_visibility)),
        default_visibility_ready: Signal::new(
            session.as_ref().is_some_and(|s| s.default_visibility_ready),
        ),
        default_visibility_write: PreferenceWrite::new(),
        last_published: Signal::new(
            session
                .as_ref()
                .and_then(|s| composer::last_scope(&s.account.id)),
        ),
        quote_settings: Signal::new(QuoteSettingsLoad::default()),
        quote_settings_epoch: Signal::new(0),
        notices: Signal::new(notices::NoticeState::new(
            session.as_ref().map_or(0, |s| s.dismissed_notices),
        )),
        quote_notice_saving: Signal::new(false),
        quote_notice_error: Signal::new(false),

        sidebar_expanded: Signal::new(None),
        composer_open: Signal::new(false),
        composer_origin: Signal::new(None),
        composer_preview: Signal::new(None),
        composer_parent: Signal::new(None),
        reply_drafts: Signal::new(HashMap::new()),
        reply_draft_target: Signal::new(None),
        reply_draft: composer::DraftState::new(Visibility::Public),
        composer_trigger: Signal::new(None),
        composer_draft: composer::DraftState::new(Visibility::Public),
        composer_edit: Signal::new(None),
        edit_sessions: Signal::new(HashMap::new()),
        publications: Signal::new(Vec::new()),
        publish_feeds: Signal::new(Vec::new()),
        redraft: Signal::new(None),
        composer_redraft: Signal::new(false),
        redraft_draft: composer::DraftState::new(Visibility::Public),
        redraft_saved: Signal::new(HashMap::new()),
        redraft_deleted: Signal::new(None),
        emoji_catalog: Signal::new(shared::EmojiCatalogCache::default()),

        max_upload_bytes: Signal::new(session.map_or(DEFAULT_UPLOAD_BYTES, |s| s.max_upload_bytes)),
        live: Signal::new("연결 준비 중".into()),

        changed_notes: Signal::new(HashMap::new()),
        note_version: Signal::new(0),
        bookmark_revision: Signal::new(0),
        bookmark_page: Signal::new(None),
        bookmark_actions: bookmarks::actions::Actions::new(),
        deleted_notes: Signal::new(DeletedNotes::default()),
    });
    let state = use_context::<AppState>();
    composer::publishing::use_unload_warning(state);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        state.display.watch(state.interactive, state.account);
        use_effect(move || appearance::apply_document_appearance(&state.appearance.read()));
        use_effect(move || {
            (state.viewer_revision)();
            let account = state.account.peek();
            appearance::apply_account_background(account.as_ref().map(|user| user.id.as_str()));
        });
    }
    rsx! {
        SiteTitle {}
        document::Meta { name: "theme-color", content: "#26796b" }
        document::Meta { name: "nyatilake-appearance-theme", content: appearance::theme_value(initial_appearance.theme) }
        document::Meta { name: "nyatilake-appearance-font-size", content: appearance::font_size_value(initial_appearance.font_size) }
        if let Some(palette) = initial_palette {
            document::Meta { name: "nyatilake-appearance-palette", content: palette }
        }
        document::Script { "{appearance::APPEARANCE_SCRIPT}" }
        document::Link { rel: "manifest", href: "{PWA}/manifest.webmanifest" }
        site_icon::SiteHeadIcons {}
        document::Link { rel: "stylesheet", href: TAILWIND }
        document::Link { rel: "stylesheet", href: STYLES }
        document::Link { rel: "stylesheet", href: asset!("/assets/email.css") }
        document::Link { rel: "stylesheet", href: asset!("/assets/reports.css") }
        document::Link { rel: "stylesheet", href: asset!("/assets/weather.css") }
        document::Link { rel: "stylesheet", href: asset!("/assets/monitoring.css") }
        document::Link { rel: "stylesheet", href: EXTENSION_AVATAR }
        crate::mfm_view::MfmStyles {}
        span { id: shared::NOTIFICATION_UNREAD_DESCRIPTION, hidden: true, {i18n::Message::NotificationUnread.text()} }
        SessionConnection { recover_session }
        Router::<Route> {}
        bookmarks::actions::BookmarkOverlays {}
    }
}

#[component]
fn SiteTitle() -> Element {
    let site = shared::use_site_info();
    let site = site.read();
    let name = site
        .as_ref()
        .and_then(|site| site.as_ref().ok())
        .map(|site| site.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("NyatiLake");
    rsx! { document::Title { "{name}" } }
}
