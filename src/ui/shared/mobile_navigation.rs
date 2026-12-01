use super::{Avatar, Brand, ErrorNotice, Message};
use crate::{
    api,
    models::{Account, DisplayMode},
    ui::{
        composer::publishing::TransferStatus, note_navigation::Column, pages::ColumnIcon, AppState,
        Route, SettingsSection,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{
    ArrowLeft, Bell, Bookmark, Columns3, House, LogOut, Menu, PanelTop, PencilLine, Search,
    Settings2, ShieldCheck, X,
};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod drawer_browser;

const DRAWER_ID: &str = "mobile-drawer";
const TRIGGER_ID: &str = "mobile-menu-trigger";

#[derive(Clone, Copy)]
pub(in crate::ui) struct MobileColumns {
    pub current: Signal<Option<Column>>,
    pub requested: Signal<Option<Column>>,
}

#[component]
pub(super) fn ColumnShortcuts() -> Element {
    let mut tabs = use_context::<MobileColumns>();
    let nav = navigator();
    let timeline = matches!(use_route::<Route>(), Route::Timeline {});
    rsx! {
        nav { class: "mobile-column-shortcuts", aria_label: "타임라인 선택",
            for column in [Column::Home, Column::Local, Column::Social] {
                button { r#type: "button", aria_pressed: timeline && (tabs.current)() == Some(column),
                    onclick: move |_| {
                        tabs.requested.set(Some(column));
                        if !timeline { nav.push(Route::Timeline {}); }
                    },
                    ColumnIcon { column }
                    span { "{column.label()}" }
                }
            }
        }
    }
}

#[component]
pub(super) fn MobileNavigation(active: String, change_mode: EventHandler<DisplayMode>) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let account = (state.account)();
    let mut open = use_signal(|| false);
    let close = use_callback(move |()| {
        if *open.peek() {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            drawer_browser::close();
            open.set(false);
        }
    });

    use_effect(use_reactive((&route,), move |_| close.call(())));
    use_effect(move || {
        if (state.composer_open)() {
            close.call(());
        }
    });
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    drawer_browser::use_close_on_resize(open, close);

    rsx! {
        header { class: "mobile-app-header", inert: (state.composer_open)().then_some(""),
            button { id: TRIGGER_ID, class: "icon-button", r#type: "button", aria_label: "메뉴", title: "메뉴",
                aria_haspopup: "dialog", aria_expanded: open(), aria_controls: DRAWER_ID,
                onclick: move |_| {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    open.set(drawer_browser::show());
                }, Menu {}
            }
            if account.is_some() { ColumnShortcuts {} }
        }
        nav { class: "mobile-bottom-nav", aria_label: "하단 메뉴", inert: (state.composer_open)().then_some(""),
            if let Some(account) = account.as_ref() {
                AccountProfile { account: account.clone(), mobile: true }
            }
            TimelineLink { active: active == "home" }
            if account.is_some() {
                NotificationsLink { active: active == "notifications" }
                ComposeLauncher {}
            }
        }
        dialog { id: DRAWER_ID, class: "mobile-drawer", aria_label: "앱 메뉴",
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                event.stop_propagation();
                close.call(());
            },
            onkeydown: move |_event: KeyboardEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    let modifiers = _event.modifiers();
                    if _event.key() == Key::Tab
                        && (modifiers - Modifiers::SHIFT).is_empty()
                        && drawer_browser::wrap_tab(modifiers.contains(Modifiers::SHIFT))
                    {
                        _event.prevent_default();
                    }
                }
            },
            div { class: "mobile-drawer-scrim", aria_hidden: "true", onclick: move |_| close.call(()) }
            div { class: "mobile-drawer-panel",
                div { class: "mobile-drawer-heading",
                    Brand { on_navigate: close }
                    button { class: "icon-button", r#type: "button", autofocus: true,
                        aria_label: "메뉴 닫기", title: "메뉴 닫기", onclick: move |_| close.call(()), X {} }
                }
                nav { class: "sidebar-nav", aria_label: "앱 메뉴",
                    SidebarLinks { active: active.clone(), on_navigate: close }
                    ManagementLinks { active, on_navigate: close }
                    div { class: "sidebar-bottom",
                        TransferStatus {}
                        if account.is_some() {
                            ConnectionStatus {}
                            ModeSwitch { change_mode }
                            LogoutButton { navigation: true }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn TimelineLink(active: bool) -> Element {
    rsx! {
        Link { to: Route::Timeline {}, aria_label: "타임라인", title: "타임라인",
            class: nav_class(active), aria_current: active.then_some("page"), House {} span { "타임라인" } }
    }
}

#[component]
pub(super) fn NotificationsLink(active: bool) -> Element {
    rsx! {
        Link { to: Route::Notifications {}, aria_label: "알림", title: "알림",
            class: nav_class(active), aria_current: active.then_some("page"), Bell {} span { "알림" } }
    }
}

#[component]
pub(super) fn SidebarLinks(active: String, #[props(default)] on_navigate: Option<EventHandler<()>>) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let nav = navigator();
    let account = state.account.read();
    let follow = move |_| { if let Some(on_navigate) = on_navigate { on_navigate.call(()); } };
    rsx! {
        if account.is_some() {
            if let Some(close) = on_navigate.filter(|_| matches!(route, Route::AppNote { .. })) {
                button { class: "nav-item", r#type: "button", onclick: move |_| {
                    close.call(());
                    if nav.can_go_back() { nav.go_back(); } else { nav.replace(Route::Timeline {}); }
                }, ArrowLeft {} span { "뒤로" } }
            }
            Link { to: Route::SearchPage {}, aria_label: "검색", title: "검색", class: nav_class(active == "search"),
                aria_current: (active == "search").then_some("page"), onclick: follow, Search {} span { "검색" } }
            Link { to: Route::Bookmarks {}, aria_label: Message::Bookmarks.text(), title: Message::Bookmarks.text(),
                class: nav_class(active == "bookmarks"), aria_current: (active == "bookmarks").then_some("page"),
                onclick: follow, Bookmark {} span { {Message::Bookmarks.text()} } }
        }
    }
}

#[component]
pub(super) fn ManagementLinks(active: String, #[props(default)] on_navigate: Option<EventHandler<()>>) -> Element {
    let state = use_context::<AppState>();
    let follow = move |_| { if let Some(close) = on_navigate { close.call(()); } };
    rsx! {
        if state.account.read().as_ref().is_some_and(|account| account.is_admin) {
            Link { to: Route::Admin {}, aria_label: "서버 관리", title: "서버 관리",
                class: "nav-item", onclick: follow, ShieldCheck {} span { "서버 관리" } }
        }
        Link { to: Route::Settings { section: SettingsSection::Profile }, aria_label: "설정", title: "설정",
            class: nav_class(active == "settings"), aria_current: (active == "settings").then_some("page"),
            onclick: follow, Settings2 {} span { "설정" } }
    }
}

fn nav_class(active: bool) -> &'static str {
    if active { "nav-item active" } else { "nav-item" }
}

#[component]
pub(super) fn ConnectionStatus() -> Element {
    let state = use_context::<AppState>();
    rsx! {
        p { class: "connection-status", role: "status", title: "{state.live}",
            span { class: if (state.live)() == "실시간 연결됨" { "status-dot connected" } else { "status-dot" } }
            span { "{state.live}" }
        }
    }
}

#[component]
pub(super) fn ModeSwitch(change_mode: EventHandler<DisplayMode>) -> Element {
    let state = use_context::<AppState>();
    let mode = (state.mode)();
    let mode_busy = (state.mode_saving)();
    rsx! {
        div { class: "mode-switch sidebar-mode-switch", role: "group", aria_label: "화면 모드",
            button { class: if mode == DisplayMode::Single { "selected" } else { "" }, title: "1칼럼", aria_label: "1칼럼 보기", aria_pressed: mode == DisplayMode::Single, disabled: mode_busy, onclick: move |_| change_mode.call(DisplayMode::Single), PanelTop {} span { "1칼럼" } }
            button { class: if mode == DisplayMode::Deck { "selected" } else { "" }, title: "덱", aria_label: "덱 보기", aria_pressed: mode == DisplayMode::Deck, disabled: mode_busy, onclick: move |_| change_mode.call(DisplayMode::Deck), Columns3 {} span { "덱" } }
        }
    }
}

#[component]
pub(super) fn AccountProfile(account: Account, #[props(default)] mobile: bool) -> Element {
    let username = account.username.clone();
    rsx! {
        Link { to: Route::AppProfile { username }, class: "account-switch",
            aria_label: "내 프로필", title: "내 프로필",
            Avatar { account: account.clone() }
            if !mobile {
                span { class: "account-label", strong { "{account.display_name}" } small { "@{account.username}" } }
            }
        }
    }
}

#[component]
pub(super) fn ComposeLauncher() -> Element {
    let state = use_context::<AppState>();
    let mut opener = use_signal(|| None::<std::rc::Rc<MountedData>>);
    rsx! {
        button { class: "button button-primary compose-launch", title: "새 글 쓰기", aria_label: "새 글 쓰기",
            aria_haspopup: "dialog", r#type: "button", disabled: !(state.interactive)(),
            onmounted: move |event| opener.set(Some(event.data())),
            onclick: move |_| state.open_composer(None, opener.peek().clone()),
            PencilLine {} span { class: "desktop-compose-label", "새 글 쓰기" } span { class: "mobile-compose-label", "글쓰기" }
        }
    }
}

#[component]
pub(in crate::ui) fn LogoutButton(#[props(default)] navigation: bool) -> Element {
    let state = use_context::<AppState>();
    let nav = navigator();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        button { r#type: "button", class: if navigation { "nav-item" } else { "button button-quiet" }, disabled: busy(),
            aria_label: if busy() { "로그아웃 중" } else { "로그아웃" }, title: "로그아웃",
            onclick: move |_| {
                busy.set(true);
                error.set(None);
                dioxus::core::spawn_forever(async move {
                    match api::logout().await {
                        Ok(()) => { state.set_account(None); nav.push(Route::Login {}); }
                        Err(err) => {
                            if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                            if let Ok(mut busy) = busy.try_write() { *busy = false; }
                        }
                    }
                });
            }, LogOut {} span { if busy() { "로그아웃 중" } else { "로그아웃" } }
        }
        if let Some(message) = error() { ErrorNotice { message } }
    }
}
