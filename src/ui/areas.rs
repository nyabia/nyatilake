use super::{
    admin,
    composer::{Composer, ComposerProps},
    legal,
    note_navigation::{current_placement, Workspace},
    pages, settings, AppState, Route, SettingsSection,
};
use dioxus::prelude::*;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use wasm_splitter as wasm_split;

#[component]
pub(super) fn AppLayout() -> Element {
    let active = match use_route::<super::Route>() {
        super::Route::Settings { .. } => "settings",
        super::Route::SearchPage {} => "search",
        super::Route::Bookmarks {} => "bookmarks",
        super::Route::AppProfile { .. } => "profile",
        _ => "home",
    };
    rsx! {
        super::shared::AppShell { active,
            AppContent {}
        }
    }
}

#[component]
pub(super) fn PublicLayout() -> Element {
    let mut state = use_context::<AppState>();
    use_drop(move || state.composer_open.set(false));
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
    let site = site_info().and_then(Result::ok).unwrap_or_default();
    let route = use_route::<super::Route>();
    let class = match route {
        super::Route::Landing {} => "public-layout public-home",
        super::Route::Login {} | super::Route::Signup {} => "public-layout public-login",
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
            if matches!(route, super::Route::Landing {} | super::Route::Login {} | super::Route::Signup {} | super::Route::Rules {} | super::Route::Privacy {} | super::Route::Terms {}) {
                super::shared::PublicFooter { site }
            }
        }
        if let Some(account) = (state.account)().filter(|_| (state.composer_open)()) {
            InlineComposer { key: "{account.id}-{scope}", parent, modal_open: state.composer_open,
                on_posted: move |_| state.close_composer(),
            }
        }

    }
}

#[derive(Clone, PartialEq)]
enum PublicPage {
    Landing,
    Login,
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
    render_public(page)
}

fn render_public(page: PublicPage) -> Element {
    match page {
        PublicPage::Landing => rsx! { pages::Landing {} },
        PublicPage::Login => rsx! { pages::AccountForm { joining: false } },
        PublicPage::Signup => rsx! { pages::AccountForm { joining: true } },
        PublicPage::Rules => rsx! { legal::Rules {} },
        PublicPage::Terms => rsx! { legal::Terms {} },
        PublicPage::Privacy => rsx! { legal::Privacy {} },
        PublicPage::Note(id) => rsx! { pages::NotePage { id } },
        PublicPage::Profile(username) => rsx! { pages::ProfilePage { username } },
        PublicPage::Missing(segments) => rsx! { pages::NotFound { segments } },
    }
}

#[derive(Clone, PartialEq)]
enum AppPage {
    Workspace,
    Settings(SettingsSection),
}

enum AppView {
    Page(AppPage),
    InlineComposer(Box<ComposerProps>),
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
static APP_MODULE: wasm_split::LazyLoader<AppView, Element> =
    wasm_split::lazy_loader!(extern "app" fn render_app(view: AppView) -> Element);

#[component]
fn AppContent() -> Element {
    let mut mounted = use_signal(|| false);
    use_effect(move || mounted.set(true));
    rsx! {
        if mounted() {
            SuspenseBoundary { fallback: |_| rsx! { super::shared::Loading {} }, AppOutlet {} }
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
fn AppOutlet() -> Element {
    use_app_module()?;
    let state = use_context::<AppState>();
    let viewer = (state.account)()
        .map(|account| account.id)
        .unwrap_or_default();
    let route = use_route::<Route>();
    let page = match route {
        Route::Settings { section } => AppPage::Settings(section),
        _ => AppPage::Workspace,
    };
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
    use_drop(move || state.composer_open.set(false));
    let parent = (state.composer_parent)();
    let scope = parent
        .as_ref()
        .map(|note| note.id.clone())
        .unwrap_or_default();
    rsx! {
        div { inert: (state.composer_open)().then_some(""),
            match page {
                AppPage::Workspace => rsx! { AppWorkspace {} },
                AppPage::Settings(section) => rsx! { settings::SettingsScreen { section } },
            }
        }
        if let Some(account) = (state.account)() {
            Composer { key: "{account.id}-{scope}", parent, modal_open: state.composer_open,
                on_posted: move |_| state.close_composer(),
            }
        }
    }
}

#[component]
fn AppWorkspace() -> Element {
    let route = use_route::<Route>();
    let state = use_context::<AppState>();
    let deck = (state.mode)() == crate::models::DisplayMode::Deck;
    let placement = current_placement();
    let note_id = match &route {
        Route::AppNote { id } => Some(id.clone()),
        _ => None,
    };
    let source = match route {
        Route::SearchPage {} => Workspace::Search,
        Route::Bookmarks {} => Workspace::Bookmarks,
        Route::AppProfile { username } => Workspace::Profile(username),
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
        if source == Workspace::Search {
            div { hidden: detail, AppSearch {} }
        }
        if source == Workspace::Bookmarks {
            div { hidden: detail, AppBookmarks {} }
        }
        if let Workspace::Profile(username) = &source {
            div { hidden: detail, AppProfileArea { key: "{username}", username: username.clone() } }
        }
        if timeline_initialized.get() {
            pages::Timeline { deck, note_id, placement, shown: show_timeline }
        }
    }
}

#[component]
fn AppSearch() -> Element {
    use_context_provider(|| super::note_navigation::NotePlacement {
        from: Workspace::Search,
        ..Default::default()
    });
    rsx! { super::search::Search {} }
}

#[component]
fn AppBookmarks() -> Element {
    use_context_provider(|| super::note_navigation::NotePlacement {
        from: Workspace::Bookmarks,
        ..Default::default()
    });
    rsx! { super::bookmarks::SavedNotes {} }
}

#[component]
fn AppProfileArea(username: String) -> Element {
    let signed_in = (use_context::<AppState>().account)().is_some();
    if !signed_in {
        return rsx! { super::shared::SignInPrompt {} };
    }
    rsx! { AppProfileContent { username } }
}

#[component]
fn AppProfileContent(username: String) -> Element {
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
    let _ = section;
    rsx! {}
}
#[component]
pub fn Admin() -> Element {
    rsx! { AdminSection { section: admin::AdminSection::General } }
}

#[component]
pub fn AdminSection(section: admin::AdminSection) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    let mut mounted = use_signal(|| false);
    use_effect(move || mounted.set(true));
    if mounted() {
        rsx! { AdminArea { key: "{viewer}", section } }
    } else {
        rsx! { super::shared::Loading {} }
    }
}

#[component]
pub fn SearchPage() -> Element {
    rsx! {}
}

#[component]
pub fn Bookmarks() -> Element {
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
