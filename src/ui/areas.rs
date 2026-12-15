use super::{
    admin,
    composer::publishing::{PublicationOrigin, TransferStatus},
    composer::{Composer, ComposerProps},
    legal,
    note_navigation::{current_placement, Workspace},
    pages, settings, AppState, Route, SessionStatus, SettingsSection,
};
use dioxus::prelude::*;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use wasm_splitter as wasm_split;

#[component]
pub(super) fn PrivateLayout() -> Element {
    let state = use_context::<AppState>();
    let nav = navigator();
    use_effect(move || {
        if (state.session_status)() == SessionStatus::Ready && state.account.read().is_none() {
            nav.replace(Route::Landing {});
        }
    });
    if state.account.read().is_some() {
        return rsx! { Outlet::<Route> {} super::shared::ShortcutGuide {} };
    }

    match (state.session_status)() {
        SessionStatus::Checking => rsx! { super::shared::Loading {} },
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        SessionStatus::Unavailable => rsx! {
            super::shared::ErrorNotice { message: "로그인 상태를 확인하지 못했어요. 페이지를 새로고침해 주세요." }
        },
        SessionStatus::Ready => {
            #[cfg(feature = "server")]
            redirect_guest();
            VNode::empty()
        }
    }
}

#[cfg(feature = "server")]
fn redirect_guest() {
    use dioxus::fullstack::{
        http::{header, HeaderValue, StatusCode},
        FullstackContext,
    };

    if let Some(context) = FullstackContext::current() {
        context.add_response_header(header::LOCATION, HeaderValue::from_static("/"));
        context.add_response_header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        context.add_response_header(header::VARY, HeaderValue::from_static("Cookie"));
        FullstackContext::commit_http_status(StatusCode::TEMPORARY_REDIRECT, None);
    }
}

#[component]
pub(super) fn AppLayout() -> Element {
    let active = match use_route::<super::Route>() {
        super::Route::SearchPage { .. } => "search",
        super::Route::Notifications {} => "notifications",
        super::Route::Widgets {} => "widgets",
        super::Route::Bookmarks {} | super::Route::BookmarkFolder { .. } => "bookmarks",
        super::Route::AppProfile { .. } => "profile",
        _ => "home",
    };
    rsx! {
        super::shared::AppShell { active,
            AppContent { page: AppPage::Workspace }
        }
    }
}

#[component]
pub(super) fn PublicLayout() -> Element {
    let mut state = use_context::<AppState>();
    use_drop(move || {
        state.composer_open.set(false);
        state.composer_origin.set(None);
    });
    let site_info =
        use_context::<Signal<Option<Result<crate::models::site::SiteInfo, ServerFnError>>>>();
    let site = site_info().and_then(Result::ok).unwrap_or_default();
    let route = use_route::<super::Route>();
    let class = match route {
        super::Route::Landing {} => "public-layout public-home",
        super::Route::Login {} | super::Route::Signup {} | super::Route::PasswordRecovery {} => {
            "public-layout public-login"
        }
        _ => "public-layout",
    };
    let parent = (state.composer_parent)();
    let scope = parent
        .as_ref()
        .map(|note| note.id.clone())
        .unwrap_or_default();
    rsx! {
        div { class, inert: (state.composer_open)().then_some(""),
            super::shared::PublicHeader { site: site.clone() }
            SuspenseBoundary { fallback: |_| rsx! { super::shared::Loading {} }, Outlet::<super::Route> {} }
            if matches!(route, super::Route::Landing {} | super::Route::Login {} | super::Route::Signup {} | super::Route::PasswordRecovery {} | super::Route::Rules {} | super::Route::Privacy {} | super::Route::Terms {}) {
                super::shared::PublicFooter { site }
            }
        }
        if let Some(account) = (state.account)().filter(|_| (state.composer_open)()) {
            InlineComposer { key: "{account.id}-{scope}", parent, modal_open: state.composer_open }
        }

    }
}

#[derive(Clone, PartialEq)]
enum PublicPage {
    Landing,
    Login,
    PasswordRecovery,
    Signup,
    Rules,
    Terms,
    Privacy,
    Note(String),
    Profile(String),
    Missing(Vec<String>),
}

// Public pages are the entry bundle and hydrate their SSR directly. App/admin
// load after mounting, so lazy loading cannot change the initial hydration tree.
#[component]
fn PublicArea(page: PublicPage) -> Element {
    let route = use_route::<Route>();
    rsx! {
        if matches!(&page, PublicPage::Landing | PublicPage::Note(_) | PublicPage::Profile(_)) {
            TransferStatus { origin: PublicationOrigin::Page(route) }
        }
        {render_public(page)}
    }
}

fn render_public(page: PublicPage) -> Element {
    match page {
        PublicPage::Landing => rsx! { pages::public::Landing {} },
        PublicPage::Login => rsx! { pages::auth::AccountForm { joining: false } },
        PublicPage::PasswordRecovery => rsx! { pages::auth::PasswordRecovery {} },
        PublicPage::Signup => rsx! { pages::auth::AccountForm { joining: true } },
        PublicPage::Rules => rsx! { legal::Rules {} },
        PublicPage::Terms => rsx! { legal::Terms {} },
        PublicPage::Privacy => rsx! { legal::Privacy {} },
        PublicPage::Note(id) => rsx! { pages::public::NotePage { id } },
        PublicPage::Profile(username) => rsx! { pages::public::ProfilePage { username } },
        PublicPage::Missing(segments) => rsx! { pages::public::NotFound { segments } },
    }
}

#[derive(Clone, PartialEq)]
enum AppPage {
    Workspace,
    Settings {
        section: SettingsSection,
        mobile: bool,
    },
}

enum AppView {
    Page(AppPage),
    InlineComposer(Box<ComposerProps>),
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
static APP_MODULE: wasm_split::LazyLoader<AppView, Element> =
    wasm_split::lazy_loader!(extern "app" fn render_app(view: AppView) -> Element);

#[component]
fn AppContent(page: AppPage) -> Element {
    let mut mounted = use_signal(|| false);
    use_effect(move || mounted.set(true));
    rsx! {
        if mounted() {
            SuspenseBoundary { fallback: |_| rsx! { super::shared::Loading {} }, AppOutlet { page } }
        } else {
            super::shared::Loading {}
        }
    }
}

fn use_app_module() -> Result<(), RenderError> {
    use_resource(|| async {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            APP_MODULE.load().await
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        {
            true
        }
    })
    .suspend()?;
    Ok(())
}

#[component]
fn AppOutlet(page: AppPage) -> Element {
    use_app_module()?;
    let state = use_context::<AppState>();
    let viewer = (state.account)()
        .map(|account| account.id)
        .unwrap_or_default();
    // Keep one mounted workspace while the URL changes between a feed and its note.
    rsx! { AppArea { key: "{viewer}", page } }
}

#[component]
fn AppArea(page: AppPage) -> Element {
    app_view(AppView::Page(page))
}

#[allow(non_snake_case)]
pub(super) fn InlineComposer(props: ComposerProps) -> Element {
    rsx! { SuspenseBoundary { fallback: |_| rsx! { super::shared::Loading {} },
        LoadedInlineComposer { ..props }
    } }
}

#[allow(non_snake_case)]
fn LoadedInlineComposer(props: ComposerProps) -> Element {
    use_app_module()?;
    app_view(AppView::InlineComposer(Box::new(props)))
}

fn app_view(view: AppView) -> Element {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    return APP_MODULE.call(view).unwrap_or_else(
        |_| rsx! { super::shared::ErrorNotice { message: "앱을 불러오지 못했습니다." } },
    );
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    render_app(view)
}

fn render_app(view: AppView) -> Element {
    match view {
        AppView::Page(page) => rsx! { AppScreen { page } },
        AppView::InlineComposer(props) => rsx! { Composer { ..*props } },
    }
}

#[component]
fn AppScreen(page: AppPage) -> Element {
    let mut state = use_context::<AppState>();
    use_drop(move || {
        state.composer_open.set(false);
        state.composer_origin.set(None);
    });
    let parent = (state.composer_parent)();
    let scope = parent
        .as_ref()
        .map(|note| note.id.clone())
        .unwrap_or_default();
    rsx! {
        div { inert: (state.composer_open)().then_some(""),
            match page {
                AppPage::Workspace => rsx! { AppWorkspace {} },
                AppPage::Settings { section, mobile } => rsx! { settings::SettingsScreen { section, mobile } },
            }
        }
        if let Some(account) = (state.account)() {
            Composer { key: "{account.id}-{scope}", parent, modal_open: state.composer_open }
        }
    }
}

#[component]
fn AppWorkspace() -> Element {
    let route = use_route::<Route>();
    let state = use_context::<AppState>();
    let deck = (state.mode)() == crate::models::preferences::DisplayMode::Deck;
    let viewer = (state.viewer_revision)();
    let placement = current_placement();
    let note_id = match &route {
        Route::AppNote { id } => Some(id.clone()),
        _ => None,
    };
    let source = match &route {
        Route::Notifications {} | Route::Widgets {} => Workspace::Timeline,
        Route::SearchPage { query } => Workspace::Search(query.clone()),
        Route::Bookmarks {} => Workspace::Bookmarks(None),
        Route::BookmarkFolder { folder_id } => Workspace::Bookmarks(Some(folder_id.clone())),
        Route::AppProfile { username } => Workspace::Profile(username.clone()),
        _ => placement
            .as_ref()
            .map_or(Workspace::Timeline, |place| place.from.clone()),
    };

    let detail = note_id.is_some();
    let show_timeline = detail || source == Workspace::Timeline;
    let timeline_initialized = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    if show_timeline {
        timeline_initialized.set(true);
    }
    rsx! {
        if !show_timeline {
            TransferStatus { origin: PublicationOrigin::Page(route) }
        }
        if let Workspace::Search(query) = &source {
            // Reconcile query changes as keyed fragments, not as props on a mounted search.
            for query in [query] {
                div { key: "{viewer}:{query}", hidden: detail, AppSearch { query: query.clone() } }
            }
        }
        if let Workspace::Bookmarks(folder) = &source {
            div { hidden: detail, super::bookmarks::SavedNotes { folder: folder.clone() } }
        }
        if let Workspace::Profile(username) = &source {
            for username in [username] {
                div { key: "{username}", hidden: detail, AppProfileArea { username: username.clone() } }
            }
        }
        if timeline_initialized.get() {
            pages::timeline::Timeline { deck, note_id, placement, shown: show_timeline }
        }
    }
}

#[component]
fn AppSearch(query: super::search::SearchQuery) -> Element {
    use_context_provider(|| super::note_navigation::NotePlacement {
        from: Workspace::Search(query.clone()),
        ..Default::default()
    });
    rsx! { super::search::Search { query } }
}

#[component]
fn AppProfileArea(username: String) -> Element {
    use_context_provider(|| super::note_navigation::NotePlacement {
        from: Workspace::Profile(username.clone()),
        ..Default::default()
    });
    rsx! { super::app_profile::AppProfile { username } }
}

#[component]
fn AdminArea(section: admin::AdminSection) -> Element {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    static MODULE: wasm_split::LazyLoader<admin::AdminSection, Element> = wasm_split::lazy_loader!(extern "admin" fn render_admin(section: admin::AdminSection) -> Element);
    use_resource(|| async {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            MODULE.load().await
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        {
            true
        }
    })
    .suspend()?;
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    return MODULE.call(section).unwrap_or_else(
        |_| rsx! { super::shared::ErrorNotice { message: "관리 화면을 불러오지 못했습니다." } },
    );
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    render_admin(section)
}

fn render_admin(section: admin::AdminSection) -> Element {
    rsx! { admin::Admin { section } }
}

#[component]
pub fn Landing() -> Element {
    rsx! { PublicArea { page: PublicPage::Landing } }
}
#[component]
pub fn Login() -> Element {
    rsx! { PublicArea { page: PublicPage::Login } }
}

#[component]
pub fn PasswordRecovery() -> Element {
    rsx! { PublicArea { page: PublicPage::PasswordRecovery } }
}
#[component]
pub fn Signup() -> Element {
    rsx! { PublicArea { page: PublicPage::Signup } }
}
#[component]
pub fn Rules() -> Element {
    rsx! { PublicArea { page: PublicPage::Rules } }
}
#[component]
pub fn Terms() -> Element {
    rsx! { PublicArea { page: PublicPage::Terms } }
}
#[component]
pub fn Privacy() -> Element {
    rsx! { PublicArea { page: PublicPage::Privacy } }
}
#[component]
pub fn NotePage(id: String) -> Element {
    rsx! { PublicArea { page: PublicPage::Note(id) } }
}
#[component]
pub fn ProfilePage(username: String) -> Element {
    rsx! { PublicArea { page: PublicPage::Profile(username) } }
}
#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    if let [segment] = segments.as_slice() {
        if let Some(handle) = segment.strip_prefix('@').filter(|name| !name.is_empty()) {
            return rsx! { PublicArea { page: PublicPage::Profile(handle.to_owned()) } };
        }
    }
    rsx! { PublicArea { page: PublicPage::Missing(segments) } }
}
#[component]
pub fn Timeline() -> Element {
    rsx! {}
}
#[component]
pub fn Settings(section: SettingsSection) -> Element {
    let narrow = use_settings_viewport();
    let Some(mobile) = narrow() else {
        return rsx! { super::shared::Loading {} };
    };
    let page = AppPage::Settings { section, mobile };
    if mobile {
        rsx! { main { class: "settings-mobile-page", AppContent { page } } }
    } else {
        rsx! { super::shared::AppShell { active: "settings", AppContent { page } } }
    }
}

fn use_settings_viewport() -> Signal<Option<bool>> {
    let mut narrow = use_signal(|| None);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let mut listener = use_signal(|| None::<document::Eval>);
        use_effect(move || {
            let mut eval = document::eval(
                r#"
                const media = matchMedia('(width <= 47.5em)');
                const send = () => dioxus.send(media.matches);
                media.addEventListener('change', send);
                send();
                try { await dioxus.recv(); }
                finally { media.removeEventListener('change', send); }
            "#,
            );
            listener.set(Some(eval));
            spawn(async move {
                while let Ok(matches) = eval.recv::<bool>().await {
                    narrow.set(Some(matches));
                }
            });
        });
        use_drop(move || {
            if let Some(eval) = *listener.peek() {
                let _ = eval.send(());
            }
        });
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    use_effect(move || narrow.set(Some(false)));
    narrow
}
#[component]
pub fn Admin(query: admin::AdminQuery) -> Element {
    rsx! { AdminSection { section: query.section } }
}

#[component]
pub fn AdminSection(section: admin::AdminSection) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    let mut mounted = use_signal(|| false);
    use_effect(move || mounted.set(true));
    if mounted() {
        rsx! {
            SuspenseBoundary { fallback: |_| rsx! { super::shared::Loading {} },
                AdminArea { key: "{viewer}", section }
            }
        }
    } else {
        rsx! { super::shared::Loading {} }
    }
}

#[component]
pub fn SearchPage(query: super::search::SearchQuery) -> Element {
    let _ = query;
    rsx! {}
}

#[component]
pub fn Notifications() -> Element {
    rsx! {}
}

#[component]
pub fn Bookmarks() -> Element {
    rsx! {}
}

#[component]
pub fn BookmarkFolder(folder_id: String) -> Element {
    let _ = folder_id;
    rsx! {}
}

#[component]
pub fn AppNote(id: String) -> Element {
    let _ = id;
    rsx! {}
}

#[component]
pub fn AppProfile(username: String) -> Element {
    let _ = username;
    rsx! {}
}
