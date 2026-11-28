mod appearance;
pub(crate) mod cat_display;
mod deck_order;
mod admin;
mod app_profile;
mod areas;
mod bookmarks;
mod composer;
mod feed;
mod i18n;
mod legal;
mod note_navigation;
mod pages;
pub(crate) use note_navigation::{local_domain, profile_link};
pub(crate) use shared::{EmojiText, Twemoji};
mod profile_header;
pub(crate) use profile_header::profile_error_message;
mod revisions;
use revisions::RevisionPage;
mod public_note;
mod search;
mod settings;
mod shared;
mod time;
mod youtube;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
use crate::api;
use crate::models::*;
use areas::*;
use dioxus::prelude::*;
use legal::PolicyLayout;
pub use settings::SettingsSection;
use std::collections::{HashMap, HashSet};

const PWA: Asset = asset!("/assets/pwa", AssetOptions::folder());
const TAILWIND: Asset = asset!("/assets/tailwind.css");
const STYLES: Asset = asset!("/assets/app.css");
const EXTENSION_AVATAR: Asset = asset!("/assets/extension-avatar.css");

#[derive(Debug, Clone, Routable, PartialEq)]
pub enum Route {
    #[layout(AppLayout)]
    #[route("/app")]
    Timeline {},
    #[route("/app/notifications")]
    Notifications {},
    #[route("/app/note/:id")]
    AppNote { id: String },
    #[route("/search")]
    SearchPage {},
    #[route("/bookmarks")]
    Bookmarks {},
    #[route("/app/profile/:username")]
    AppProfile { username: String },
    #[route("/settings/:..section")]
    Settings { section: SettingsSection },
    #[end_layout]
    #[route("/admin")]
    Admin {},
    #[route("/admin/:section")]
    AdminSection { section: admin::AdminSection },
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
    #[route("/notes/:id/history")]
    RevisionPage { id: String },
    #[route("/notes/:id")]
    NotePage { id: String },
    #[route("/users/:username")]
    ProfilePage { username: String },
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub interactive: Signal<bool>,
    pub account: Signal<Option<Account>>,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    display: cat_display::Session,
    pub viewer_revision: Signal<u64>,
    pub revision: Signal<u64>,
    pub incoming: Signal<u64>,
    pub home_incoming: Signal<u64>,
    pub local_incoming: Signal<u64>,
    pub notifications_incoming: Signal<u64>,
    pub follow_requests_incoming: Signal<u64>,
    pub follow_locked: Signal<bool>,
    pub visible_notes: Signal<HashMap<String, usize>>,
    pub mode: Signal<DisplayMode>,
    pub mode_saving: Signal<bool>,
    pub appearance: Signal<Appearance>,
    deck_order: Signal<deck_order::DeckOrder>,
    pub sidebar_expanded: Signal<Option<bool>>,
    pub composer_open: Signal<bool>,
    pub composer_parent: Signal<Option<Note>>,
    reply_drafts: Signal<HashMap<String, composer::DraftValues>>,
    reply_draft_target: Signal<Option<String>>,
    reply_draft: composer::DraftState,
    pub composer_trigger: Signal<Option<std::rc::Rc<MountedData>>>,
    pub composer_draft: composer::DraftState,
    emoji_catalog: Signal<shared::EmojiCatalogCache>,
    search_submission: Signal<Option<(String, SearchKind)>>,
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
            self.search_submission.set(None);
            self.changed_notes.write().clear();
            self.deleted_notes.write().clear();
            if viewer_changed {
                self.appearance.set(Appearance::default());
                self.composer_draft.clear();
                self.reply_draft.clear();
                self.reply_draft_target.set(None);
                self.reply_drafts.write().clear();
                self.composer_parent.set(None);
                self.composer_trigger.set(None);
                self.composer_open.set(false);
            }
        }
        self.account.set(account);
    }

    fn open_composer(mut self, parent: Option<Note>, trigger: Option<std::rc::Rc<MountedData>>) {
        if (self.composer_open)() {
            return;
        }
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
                let owner = self
                    .account
                    .peek()
                    .as_ref()
                    .map(|account| account.id.clone());
                self.reply_draft
                    .load(drafts.remove(&note.id), note.visibility, owner);
                self.reply_draft_target.set(Some(note.id.clone()));
            }
        }
        self.composer_parent.set(parent);
        self.composer_trigger.set(trigger);
        self.composer_open.set(true);
    }

    pub fn close_composer(mut self) {
        self.composer_open.set(false);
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
    appearance: Appearance,
    max_upload_bytes: u64,
}

impl SessionView {
    async fn initial() -> Result<Option<Self>, ()> {
        #[cfg(feature = "server")]
        {
            let Some(user) = crate::server::auth::current_user().await.map_err(|_| ())? else {
                return Ok(None);
            };
            let appearance = crate::server::settings::appearance_for(&user.id)
                .await
                .unwrap_or_default();
            Ok(Some(Self {
                account: user.account(false),
                display_mode: user.display_mode(),
                appearance,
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
            Ok(settings) => Self {
                account: settings.account,
                display_mode: settings.display_mode,
                appearance: settings.appearance,
                max_upload_bytes: settings.max_upload_bytes,
            },
            Err(_) => Self {
                account,
                display_mode: DisplayMode::Single,
                appearance: Appearance::default(),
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

    let mut site_info = use_context_provider(|| Signal::new(None));
    match use_server_future(crate::api::site_info) {
        Ok(info) => {
            if site_info.peek().is_none() {
                site_info.set(info());
            }
        }
        // SSR waits for metadata. During client navigation the frame can render immediately.
        #[cfg(target_arch = "wasm32")]
        Err(RenderError::Suspended(_)) => {}
        Err(error) => return Err(error),
    }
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
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        display: cat_display::Session::new(),
        viewer_revision: Signal::new(0),
        revision: Signal::new(0),

        incoming: Signal::new(0),
        home_incoming: Signal::new(0),
        local_incoming: Signal::new(0),
        notifications_incoming: Signal::new(0),
        follow_requests_incoming: Signal::new(0),
        follow_locked: Signal::new(false),

        visible_notes: Signal::new(HashMap::new()),
        mode: Signal::new(session.as_ref().map(|s| s.display_mode).unwrap_or_default()),
        mode_saving: Signal::new(false),
        appearance: Signal::new(state_appearance.clone()),
        deck_order: Signal::new(deck_order::DeckOrder::default()),

        sidebar_expanded: Signal::new(None),
        composer_open: Signal::new(false),
        composer_parent: Signal::new(None),
        reply_drafts: Signal::new(HashMap::new()),
        reply_draft_target: Signal::new(None),
        reply_draft: composer::DraftState::new(Visibility::Public),
        composer_trigger: Signal::new(None),
        composer_draft: composer::DraftState::new(Visibility::Public),
        emoji_catalog: Signal::new(shared::EmojiCatalogCache::default()),
        search_submission: Signal::new(None),

        max_upload_bytes: Signal::new(session.map_or(DEFAULT_UPLOAD_BYTES, |s| s.max_upload_bytes)),
        live: Signal::new("연결 준비 중".into()),

        changed_notes: Signal::new(HashMap::new()),
        note_version: Signal::new(0),
        bookmark_revision: Signal::new(0),
        deleted_notes: Signal::new(HashSet::new()),
    });
    deck_order::use_saved_order();
    let state = use_context::<AppState>();
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    state.display.watch(state.interactive, state.account);
    use_effect(move || appearance::apply_document_appearance(&(state.appearance)()));
    rsx! {
        document::Title { "NyatiLake" }
        document::Meta { name: "theme-color", content: "#26796b" }
        document::Meta { name: "nyatilake-appearance-theme", content: appearance::theme_value(initial_appearance.theme) }
        document::Meta { name: "nyatilake-appearance-font-size", content: appearance::font_size_value(initial_appearance.font_size) }
        if let Some(accent) = &initial_appearance.accent_color {
            document::Meta { name: "nyatilake-appearance-accent", content: accent.clone() }
        }
        document::Script { "{appearance::APPEARANCE_SCRIPT}" }
        document::Link { rel: "manifest", href: "{PWA}/manifest.webmanifest" }
        document::Link { rel: "apple-touch-icon", href: "{PWA}/icon-192.png" }
        document::Link { rel: "icon", r#type: "image/svg+xml", href: asset!("/assets/icon.svg") }
        document::Link { rel: "stylesheet", href: TAILWIND }
        document::Link { rel: "stylesheet", href: STYLES }
        document::Link { rel: "stylesheet", href: EXTENSION_AVATAR }
        crate::mfm_view::MfmStyles {}
        SessionConnection { recover_session }
        Router::<Route> {}
    }
}

#[component]
fn SessionConnection(recover_session: bool) -> Element {
    let state = use_context::<AppState>();
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        if recover_session {
            let revision = *state.viewer_revision.peek();
            if let Ok(Some(session)) = SessionView::from_api().await {
                if revision == *state.viewer_revision.peek() {
                    let mut state = state;
                    state.set_account(Some(session.account));
                    state.mode.set(session.display_mode);
                    state.appearance.set(session.appearance);
                    state.max_upload_bytes.set(session.max_upload_bytes);
                }
            }
        }
    });
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = recover_session;
    rsx! { if let Some(account) = (state.account)() { LiveUpdates { key: "{account.id}", account_id: account.id } } }
}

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
                            "다시 연결 중"
                        }
                        .into(),
                    );

                    if let Ok(mut events) = crate::live::stream_updates().await {
                        state.live.set("실시간 연결됨".into());
                        attempts = 0;
                        while let Some(event) = events.recv().await {
                            match event {
                                Ok(event) => {
                                    if event.changed_since(&mut revision) {
                                        if event.extensions || event.reset {
                                            cat_display::invalidate();
                                        }
                                        if event.reset {
                                            state.changed_notes.write().clear();
                                            state.incoming += 1;
                                        }
                                        if event.follow_requests {
                                            state.follow_requests_incoming += 1;
                                        }

                                        if event.home {
                                            state.home_incoming += 1;
                                        }

                                        if event.local {
                                            state.local_incoming += 1;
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
                                            match api::settings().await {
                                                Ok(settings) => {
                                                    state.follow_locked.set(settings.follow_locked);
                                                    state.set_account(Some(settings.account));
                                                    state.mode.set(settings.display_mode);
                                                    state.appearance.set(settings.appearance);
                                                    state
                                                        .max_upload_bytes
                                                        .set(settings.max_upload_bytes);
                                                }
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
                    state.live.set("다시 연결 중".into());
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
