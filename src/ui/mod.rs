mod admin;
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
mod preview_url;
mod legal;
mod note_navigation;
mod pages;
pub(crate) use note_navigation::{local_domain, profile_link};
pub(crate) use shared::{EmojiText, Twemoji};
mod profile_header;
mod profile_pins;
pub(crate) use profile_header::profile_error_message;
mod revisions;
use revisions::RevisionPage;
mod public_note;
mod route_query;
mod search;
mod settings;
mod shared;
pub(crate) mod site_icon;
mod time;
mod youtube;

use crate::api;
use crate::models::*;
use areas::*;
use composer::publishing::PublicationOrigin;
use dioxus::prelude::*;
use legal::PolicyLayout;
pub use settings::SettingsSection;
use std::collections::{HashMap, HashSet};

const PWA: Asset = asset!("/assets/pwa", AssetOptions::folder());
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
    AppNote { id: String },
    SearchPage { query: search::SearchQuery },
    Bookmarks {},
    AppProfile { username: String },
    Settings { section: SettingsSection },
    Admin { query: admin::AdminQuery },
    AdminSection { section: admin::AdminSection },
    Landing {},
    Signup {},
    Login {},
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
        let route = path.parse::<DioxusRoute>().map_err(|error| error.to_string())?;
        Ok(match route {
            DioxusRoute::SearchPage { .. } => Self::SearchPage { query: query.into() },
            DioxusRoute::Admin { .. } => Self::Admin { query: query.into() },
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
        if let Self::RevisionPage { id, before: None } = self {
            return write!(f, "{}/history", DioxusRoute::NotePage { id: id.clone() });
        }
        std::fmt::Display::fmt(&DioxusRoute::from(self), f)
    }
}

impl Routable for Route {
    const SITE_MAP: &'static [dioxus_router::SiteMapSegment] = DioxusRoute::SITE_MAP;

    fn render(&self, level: usize) -> Element {
        DioxusRoute::from(self).render(level)
    }
}

#[derive(Clone, Routable)]
enum DioxusRoute {
    #[layout(PrivateLayout)]
    #[layout(AppLayout)]
    #[route("/app")]
    Timeline {},
    #[route("/app/notifications")]
    Notifications {},
    #[route("/app/note/:id")]
    AppNote { id: String },
    #[route("/search?:..query")]
    SearchPage { query: search::SearchQuery },
    #[route("/bookmarks")]
    Bookmarks {},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionStatus {
    Checking,
    Ready,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    Unavailable,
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
    pub follow_requests_incoming: Signal<u64>,
    pub follow_locked: Signal<bool>,
    pub visible_notes: Signal<HashMap<String, usize>>,
    pub mode: Signal<DisplayMode>,
    pub mode_saving: Signal<bool>,
    pub mobile_primary_feed: Signal<FeedKind>,
    mobile_primary_feed_saving: Signal<bool>,
    mobile_primary_feed_epoch: Signal<u64>,
    pub appearance: Signal<Appearance>,
    /// The viewer's fixed default composer scope; `None` means "last used".
    pub default_visibility: Signal<Option<Visibility>>,
    default_visibility_ready: Signal<bool>,
    default_visibility_epoch: Signal<u64>,
    last_published: Signal<Option<Visibility>>,
    quote_settings: Signal<Option<(bool, bool)>>,
    quote_settings_epoch: Signal<u64>,
    quote_settings_pending: Signal<bool>,
    quote_settings_failed: Signal<bool>,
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
    pub deleted_notes: Signal<HashSet<String>>,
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
            self.quote_notice_saving.set(false);
            self.changed_notes.write().clear();
            self.deleted_notes.write().clear();
            if viewer_changed {
                self.clear_publications();
                self.default_visibility.set(None);
                self.default_visibility_ready.set(false);
                self.default_visibility_epoch += 1;
                self.quote_settings.set(None);
                self.quote_settings_pending.set(false);
                self.quote_settings_epoch += 1;
                self.quote_settings_failed.set(false);
                self.quote_notice_error.set(false);
                self.mobile_primary_feed.set(FeedKind::Home);
                self.mobile_primary_feed_saving.set(false);
                self.mobile_primary_feed_epoch += 1;
                self.last_published
                    .set(account.as_ref().and_then(|user| composer::last_scope(&user.id)));
                self.appearance.set(Appearance::default());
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
        self.account.set(account);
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
    fn refresh_quote_settings(mut self) {
        if self.account.peek().is_none() {
            return;
        }
        self.quote_settings_epoch += 1;
        self.quote_settings_pending.set(true);
        let epoch = *self.quote_settings_epoch.peek();
        let viewer = *self.viewer_revision.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::quote_composer_settings().await;
            if *self.viewer_revision.peek() != viewer || *self.quote_settings_epoch.peek() != epoch {
                return;
            }
            self.quote_settings_pending.set(false);
            match result {
                Ok(settings) => {
                    let dismissed = settings.notice_dismissed
                        || self.quote_settings.peek().is_some_and(|previous| previous.1);
                    self.quote_settings.set(Some((settings.allow_quotes, dismissed)));
                    self.quote_settings_failed.set(false);
                }
                Err(_) => self.quote_settings_failed.set(true),
            }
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
            let result = api::dismiss_quote_notice().await;
            if *self.viewer_revision.peek() != viewer {
                return;
            }
            self.quote_notice_saving.set(false);
            match result {
                Ok(()) => {
                    self.quote_settings_epoch += 1;
                    let allow = self.quote_settings.peek().map_or(true, |settings| settings.0);
                    self.quote_settings.set(Some((allow, true)));
                    self.refresh_quote_settings();
                }
                Err(_) => self.quote_notice_error.set(true),
            }
        });
    }


    fn set_default_visibility(mut self, value: Option<Visibility>) {
        let was_ready = *self.default_visibility_ready.peek();
        self.default_visibility.set(value);
        self.default_visibility_ready.set(true);
        self.default_visibility_epoch += 1;
        self.sync_standalone_default(!was_ready);
    }

    fn fresh_visibility(self) -> Option<Visibility> {
        (self.default_visibility_ready)()
            .then(|| (self.default_visibility)().or_else(|| (self.last_published)()).unwrap_or_default())
    }

    fn sync_standalone_default(self, bootstrap: bool) {
        if let Some(scope) = self.fresh_visibility() {
            self.composer_draft.adopt_default(scope, bootstrap);
        }
    }

    fn refresh_recent_scope(mut self) {
        let Some(scope) = self.account.peek().as_ref().and_then(|account| {
            composer::last_scope(&account.id)
        }) else {
            return;
        };
        if *self.last_published.peek() != Some(scope) {
            self.last_published.set(Some(scope));
        }
    }

    fn record_standalone_scope(mut self, account_id: &str, visibility: Visibility) {
        composer::store_scope(account_id, visibility);
        if self.account.peek().as_ref().is_some_and(|account| account.id == account_id) {
            self.last_published.set(Some(visibility));
        }
    }

    fn settings_epochs(self) -> (u64, u64) {
        (*self.default_visibility_epoch.peek(), *self.mobile_primary_feed_epoch.peek())
    }

    fn apply_settings(mut self, settings: UserSettings, (visibility_epoch, mobile_feed_epoch): (u64, u64)) {
        self.follow_locked.set(settings.follow_locked);
        self.set_account(Some(settings.account));
        self.mode.set(settings.display_mode);
        self.appearance.set(settings.appearance);
        self.max_upload_bytes.set(settings.max_upload_bytes);
        if *self.default_visibility_epoch.peek() == visibility_epoch {
            self.set_default_visibility(settings.default_visibility);
        }
        if *self.mobile_primary_feed_epoch.peek() == mobile_feed_epoch
            && *self.mobile_primary_feed.peek() != settings.mobile_primary_feed
        {
            self.mobile_primary_feed.set(settings.mobile_primary_feed);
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
                    self.reply_draft.load_reply(drafts.remove(&note.id), note, account);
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
            let stale = self.redraft.peek().as_ref().is_some_and(|session| {
                session.seed.is_some() && session.stale_seed
            });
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

    /// Hides the replaced original everywhere without treating it as a user
    /// deletion of unrelated notes.
    pub fn mark_original_gone(mut self, original_id: &str) {
        let mut changed = self.changed_notes.write();
        if changed.len() >= 200 {
            changed.clear();
        }
        changed.remove(original_id);
        let mut deleted = self.deleted_notes.write();
        if deleted.len() >= 200 {
            deleted.clear();
        }
        deleted.insert(original_id.to_owned());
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
            match crate::api::redraft_seed(original_id.clone()).await {
                Ok(seed) => self.apply_redraft_seed(&original_id, seed),
                Err(err) => self.fail_redraft_seed(
                    &original_id,
                    format!("원글을 불러오지 못했어요. {err}"),
                ),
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
                let old = self.redraft.peek().as_ref().and_then(|session| session.seed.as_ref()).map(|seed| {
                    (seed.input.visibility, seed.input.allow_quotes)
                });
                let mut draft = self.redraft_draft;
                draft.redraft.set(true);
                draft.request_id.set(Some(request_id));
                if let Some((old_visibility, old_allow_quotes)) = old {
                    if *draft.visibility.peek() == old_visibility {
                        draft.visibility.set(seed.input.visibility);
                    }
                    if !*draft.allow_quotes_chosen.peek() && *draft.allow_quotes.peek() == old_allow_quotes {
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
        if let Some(session) = self.redraft.write().as_mut().filter(|s| s.original.id == id) {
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
        let mut deleted = self.deleted_notes.write();
        if deleted.len() >= 200 {
            deleted.clear();
        }
        deleted.insert(original_id.to_owned());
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

    pub fn note_changed(mut self, note: Note) {
        self.note_version += 1;
        // This small overlay synchronizes reactions in every visible column.
        // Feed pages remain authoritative and are fetched again on invalidation.
        let mut changed = self.changed_notes.write();
        if changed.len() >= 200 {
            changed.clear();
        }
        changed.insert(note.id.clone(), note);
    }
}

const DEFAULT_UPLOAD_BYTES: u64 = 12 * 1024 * 1024;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct SessionView {
    account: Account,
    display_mode: DisplayMode,
    #[serde(default)]
    mobile_primary_feed: FeedKind,
    #[serde(default)]
    appearance: Appearance,
    #[serde(default)]
    default_visibility: Option<Visibility>,
    #[serde(default)]
    default_visibility_ready: bool,
    max_upload_bytes: u64,
}

impl SessionView {
    async fn initial() -> Result<Option<Self>, ()> {
        #[cfg(feature = "server")]
        {
            let Some(user) = crate::server::auth::current_user().await.map_err(|_| ())? else {
                return Ok(None);
            };
            let preferences = crate::server::settings::preferences_for(&user.id).await;
            let default_visibility_ready = preferences.is_ok();
            let preferences = preferences.unwrap_or_default();
            Ok(Some(Self {
                account: user.account(false),
                display_mode: user.display_mode(),
                mobile_primary_feed: preferences.mobile_primary_feed,
                appearance: preferences.appearance,
                default_visibility: preferences.default_visibility,
                default_visibility_ready,
                max_upload_bytes: crate::server::config().upload_limit_bytes,
            }))
        }
        #[cfg(not(feature = "server"))]
        Self::from_api().await
    }

    #[cfg(any(not(feature = "server"), all(feature = "web", target_arch = "wasm32")))]
    async fn from_api() -> Result<Option<Self>, ()> {
        let Some(account) = crate::api::current_account().await.map_err(|_| ())? else {
            return Ok(None);
        };
        let session = match crate::api::settings().await {
            Ok(settings) if settings.account.id == account.id => Self {
                account: settings.account,
                display_mode: settings.display_mode,
                mobile_primary_feed: settings.mobile_primary_feed,
                appearance: settings.appearance,
                default_visibility: settings.default_visibility,
                default_visibility_ready: true,
                max_upload_bytes: settings.max_upload_bytes,
            },
            _ => Self {
                account,
                display_mode: DisplayMode::Single,
                mobile_primary_feed: FeedKind::Home,
                appearance: Appearance::default(),
                default_visibility: None,
                default_visibility_ready: false,
                max_upload_bytes: DEFAULT_UPLOAD_BYTES,
            },
        };
        Ok(Some(session))
    }
}

#[component]
pub fn App() -> Element {
    shared::use_note_header_context();
    note_navigation::use_note_history();
    let initial = use_server_future(SessionView::initial)?;
    let snapshot = initial().unwrap_or(Err(()));
    let recover_session = snapshot.is_err();
    let session = snapshot.ok().flatten();

    let initial_site = use_server_future(crate::api::site_info)?;
    use_context_provider(move || Signal::new(initial_site.peek().clone()));
    let initial_avatars = use_server_future(cat_display::initial_avatar_catalog)?;
    use_context_provider(move || cat_display::AvatarCatalog(initial_avatars));
    let mut interactive = use_signal(|| false);
    use_effect(move || interactive.set(true));
    let initial_appearance = session
        .as_ref()
        .map(|s| s.appearance.clone())
        .unwrap_or_default();
    let state_appearance = initial_appearance.clone();

    use_context_provider(move || AppState {
        interactive,
        account: Signal::new(session.as_ref().map(|s| s.account.clone())),
        session_status: Signal::new(if recover_session { SessionStatus::Checking } else { SessionStatus::Ready }),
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
        follow_requests_incoming: Signal::new(0),
        follow_locked: Signal::new(false),

        visible_notes: Signal::new(HashMap::new()),
        mode: Signal::new(session.as_ref().map(|s| s.display_mode).unwrap_or_default()),
        mode_saving: Signal::new(false),
        mobile_primary_feed: Signal::new(session.as_ref().map(|s| s.mobile_primary_feed).unwrap_or_default()),
        mobile_primary_feed_saving: Signal::new(false),
        mobile_primary_feed_epoch: Signal::new(0),
        appearance: Signal::new(state_appearance.clone()),
        default_visibility: Signal::new(session.as_ref().and_then(|s| s.default_visibility)),
        default_visibility_ready: Signal::new(
            session.as_ref().is_some_and(|s| s.default_visibility_ready),
        ),
        default_visibility_epoch: Signal::new(0),
        last_published: Signal::new(session.as_ref().and_then(|s| composer::last_scope(&s.account.id))),
        quote_settings: Signal::new(None),
        quote_settings_epoch: Signal::new(0),
        quote_settings_pending: Signal::new(false),
        quote_settings_failed: Signal::new(false),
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
        deleted_notes: Signal::new(HashSet::new()),
    });
    let state = use_context::<AppState>();
    composer::publishing::use_unload_warning(state);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    state.display.watch(state.interactive, state.account);
    use_effect(move || appearance::apply_document_appearance(&(state.appearance)()));
    rsx! {
        SiteTitle {}
        document::Meta { name: "theme-color", content: "#26796b" }
        document::Meta { name: "nyatilake-appearance-theme", content: appearance::theme_value(initial_appearance.theme) }
        document::Meta { name: "nyatilake-appearance-font-size", content: appearance::font_size_value(initial_appearance.font_size) }
        if let Some(accent) = &initial_appearance.accent_color {
            document::Meta { name: "nyatilake-appearance-accent", content: accent.clone() }
        }
        document::Script { "{appearance::APPEARANCE_SCRIPT}" }
        document::Link { rel: "manifest", href: "{PWA}/manifest.webmanifest" }
        site_icon::SiteHeadIcons {}
        document::Link { rel: "stylesheet", href: TAILWIND }
        document::Link { rel: "stylesheet", href: STYLES }
        document::Link { rel: "stylesheet", href: EXTENSION_AVATAR }
        crate::mfm_view::MfmStyles {}
        SessionConnection { recover_session }
        Router::<Route> {}
    }
}

#[component]
fn SiteTitle() -> Element {
    let site = shared::use_site_info();
    let site = site.read();
    let name = site.as_ref().and_then(|site| site.as_ref().ok())
        .map(|site| site.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("NyatiLake");
    rsx! { document::Title { "{name}" } }
}

#[component]
fn SessionConnection(recover_session: bool) -> Element {
    let state = use_context::<AppState>();
    let mut quote_context = use_signal(|| None::<(String, bool, u64)>);
    use_effect(move || {
        let account = (state.account)().map(|account| account.id);
        let open = (state.composer_open)();
        let viewer = (state.viewer_revision)();
        if !(state.interactive)() {
            return;
        }
        let next = account.map(|id| (id, open, viewer));
        let should_load = next.as_ref().is_some_and(|(id, open, viewer)| {
            quote_context.peek().as_ref().is_none_or(|(previous_id, previous_open, previous_viewer)| {
                previous_id != id || previous_viewer != viewer || (*open && !previous_open)
            })
        });
        quote_context.set(next);
        if should_load {
            state.refresh_quote_settings();
        }
    });
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        if !recover_session {
            return;
        }
        let revision = *state.viewer_revision.peek();
        let result = SessionView::from_api().await;
        if revision != *state.viewer_revision.peek() {
            return;
        }

        let mut state = state;
        match result {
            Ok(Some(session)) => {
                state.set_account(Some(session.account));
                state.mode.set(session.display_mode);
                state.mobile_primary_feed.set(session.mobile_primary_feed);
                state.appearance.set(session.appearance);
                state.max_upload_bytes.set(session.max_upload_bytes);
                if session.default_visibility_ready {
                    state.set_default_visibility(session.default_visibility);
                }
            }
            Ok(None) => state.set_account(None),
            Err(()) => state.session_status.set(SessionStatus::Unavailable),
        }
    });
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = recover_session;
    rsx! { if let Some(account) = (state.account)() { LiveUpdates { key: "{account.id}", account_id: account.id } } }
}

pub(super) const LIVE_RECONNECTING: &str = "다시 연결 중";

#[component]
fn LiveUpdates(account_id: String) -> Element {
    let state = use_context::<AppState>();

    use_future(move || {
        let _account_id = account_id.clone();
        async move {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            {
                let mut state = state;
                let mut attempts = 0_u32;
                let mut revision = None;

                loop {
                    state.live.set(
                        if attempts == 0 {
                            "연결 중"
                        } else {
                            LIVE_RECONNECTING
                        }
                        .into(),
                    );

                    let viewer_revision = *state.viewer_revision.peek();
                    let stream = match crate::live::stream_updates().await {
                        Err(error) if state.expire_session(viewer_revision, &error) => return,
                        result => result,
                    };
                    if let Ok(mut events) = stream {
                        state.live.set("실시간 연결됨".into());
                        attempts = 0;
                        while let Some(event) = events.recv().await {
                            match event {
                                Ok(event) => {
                                    if event.changed_since(&mut revision) {
                                        if event.extensions || event.reset {
                                            cat_display::invalidate();
                                            state.extension_revision += 1;
                                        }
                                        if event.reset {
                                            state.changed_notes.write().clear();
                                            state.incoming += 1;
                                        }
                                        if event.follow_requests {
                                            state.follow_requests_incoming += 1;
                                        }
                                        if event.profile_pins {
                                            state.profile_pins_revision += 1;
                                        }

                                        if event.home {
                                            state.home_incoming += 1;
                                        }

                                        if event.local {
                                            state.local_incoming += 1;
                                        }

                                        if event.global {
                                            state.global_incoming += 1;
                                        }

                                        if event.notifications || event.reset {
                                            state.notifications_incoming += 1;
                                        }

                                        if event.bookmarks
                                            || event.reset
                                            || !event.deleted_ids.is_empty()
                                        {
                                            state.bookmark_revision += 1;
                                        }

                                        for id in event.deleted_ids {
                                            state.changed_notes.write().remove(&id);
                                            if state.deleted_notes.peek().len() >= 200 {
                                                state.deleted_notes.write().clear();
                                            }
                                            state.deleted_notes.write().insert(id);
                                        }

                                        let ids: Vec<_> = event
                                            .note_ids
                                            .into_iter()
                                            .filter(|id| {
                                                state.visible_notes.peek().contains_key(id)
                                            })
                                            .take(200)
                                            .collect();
                                        if !ids.is_empty() {
                                            match api::lookup_notes(ids).await {
                                                Ok(notes) => {
                                                    for note in notes {
                                                        state.note_changed(note);
                                                    }
                                                }
                                                // Reconnect performs a full synchronization after a failed targeted read.
                                                Err(_) => break,
                                            }
                                        }

                                        if event.account || event.reset {
                                            let viewer_revision = *state.viewer_revision.peek();
                                            let settings_epochs = state.settings_epochs();
                                            match api::settings().await {
                                                Ok(settings) => {
                                                    if settings.account.id != _account_id
                                                        || viewer_revision != *state.viewer_revision.peek()
                                                    {
                                                        break;
                                                    }
                                                    state.apply_settings(settings, settings_epochs);
                                                }
                                                Err(error) if state.expire_session(viewer_revision, &error) => return,
                                                Err(_) => break,
                                            }
                                        }
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    }

                    attempts = attempts.saturating_add(1);
                    state.live.set(LIVE_RECONNECTING.into());
                    let delay = (1_000_u32.saturating_mul(2_u32.pow(attempts.min(4)))).min(20_000);
                    gloo_timers::future::TimeoutFuture::new(delay).await;
                }
            }
            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
            let _ = state;
        }
    });
    rsx! {}
}
