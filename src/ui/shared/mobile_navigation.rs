use super::{Brand, ErrorNotice, Message, NotificationNavIcon, NOTIFICATION_UNREAD_DESCRIPTION};
use crate::{
    api,
    models::preferences::DisplayMode,
    ui::{
        deck_order::{use_global_publication_origin, MobileOtherColumns, MobilePrimary},
        note_navigation::Column,
        AppState, Route, SettingsSection,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{
    Activity, ArrowLeft, Bell, Bookmark, Columns3, House, LayoutGrid, LogOut, Menu, PanelTop,
    PencilLine, Search, Settings2, ShieldCheck, X,
};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod drawer_browser;

const DRAWER_ID: &str = "mobile-drawer";
pub(super) const TRIGGER_ID: &str = "mobile-menu-trigger";

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) enum MobileColumn {
    Feed(Column),
    Widget(String),
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct MobileColumns {
    pub narrow: Signal<Option<bool>>,
    pub selected: Signal<MobileColumn>,
}

pub(in crate::ui) fn use_mobile_columns() -> MobileColumns {
    let narrow = use_signal(|| None);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    drawer_browser::use_narrow_viewport(narrow);
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    use_effect(move || {
        let mut narrow = narrow;
        narrow.set(Some(false));
    });

    let state = use_context::<AppState>();
    let selected =
        use_signal(|| MobileColumn::Feed(Column::from(*state.mobile_primary_feed.peek())));
    MobileColumns { narrow, selected }
}

#[component]
pub(super) fn MobileNavigation(active: String, short_name: String) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let account = (state.account)();
    let mut open = use_signal(|| false);
    let mut menu_trigger = use_signal(|| None::<std::rc::Rc<MountedData>>);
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
        nav { class: "mobile-bottom-nav", aria_label: "하단 메뉴", inert: (state.composer_open)().then_some(""),
            button { id: TRIGGER_ID, class: "icon-button", r#type: "button", aria_label: "메뉴", title: "메뉴",
                aria_haspopup: "dialog", aria_expanded: open(), aria_controls: DRAWER_ID,
                "data-shortcut-guide-return": "",
                onmounted: move |event| menu_trigger.set(Some(event.data())),
                onclick: move |_| {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    open.set(drawer_browser::show());
                }, Menu {}
            }
            if account.is_some() {
                Link { to: Route::Widgets {}, class: nav_class(active == "widgets"),
                    aria_current: (active == "widgets").then_some("page"),
                    LayoutGrid {} span { {Message::DeckWidget.text()} }
                }
                MobileOtherColumns {}
                MobilePrimary {}
                NotificationsLink { active: active == "notifications" }
                ComposeLauncher {}
                if state.live.read().as_str() == crate::ui::app::live::LIVE_RECONNECTING {
                    p { class: "mobile-live-reconnect", role: "status",
                        Activity {} {Message::MobileLiveReconnect.text()}
                    }
                }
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
                    Brand { name: short_name, on_navigate: close }
                    button { class: "icon-button", r#type: "button", autofocus: true,
                        aria_label: "메뉴 닫기", title: "메뉴 닫기", onclick: move |_| close.call(()), X {} }
                }
                if open() {
                    nav { class: "sidebar-nav", aria_label: "앱 메뉴",
                        TimelineLink { active: active == "home", on_navigate: close }
                        SidebarLinks { active: active.clone(), on_navigate: close, menu_trigger }
                        SettingsLink { active: active == "settings", on_navigate: close }
                        if let Some(account) = account {
                            super::SidebarMore { notifications_active: active == "notifications", close_drawer: close }
                            div { class: "sidebar-bottom",
                                hr { class: "sidebar-account-divider" }
                                ConnectionStatus {}
                                super::SidebarAccount { account, close_drawer: close }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn TimelineLink(
    active: bool,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
) -> Element {
    rsx! {
        Link { to: Route::Timeline {}, aria_label: "타임라인", title: "타임라인",
            onclick: move |_| { if let Some(close) = on_navigate { close.call(()); } },
            class: nav_class(active), aria_current: active.then_some("page"), House {} span { "타임라인" } }
    }
}

#[component]
pub(super) fn NotificationsLink(
    active: bool,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
) -> Element {
    let state = use_context::<AppState>();
    let unread = (state.unread_notifications)();
    rsx! {
        Link { to: Route::Notifications {}, aria_label: "알림", title: "알림",
            aria_describedby: unread.then_some(NOTIFICATION_UNREAD_DESCRIPTION),
            onclick: move |_| { if let Some(close) = on_navigate { close.call(()); } },
            class: nav_class(active), aria_current: active.then_some("page"),
            NotificationNavIcon { unread, Bell {} } span { "알림" }
        }
    }
}

#[component]
pub(super) fn SidebarLinks(
    active: String,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
    menu_trigger: Option<Signal<Option<std::rc::Rc<MountedData>>>>,
) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let nav = navigator();
    let account = state.account.read();
    let follow = move |_| {
        if let Some(on_navigate) = on_navigate {
            on_navigate.call(());
        }
    };
    rsx! {
        if account.is_some() {
            if let Some(close) = on_navigate.filter(|_| matches!(route, Route::AppNote { .. })) {
                button { class: "nav-item", r#type: "button", onclick: move |_| {
                    close.call(());
                    if nav.can_go_back() { nav.go_back(); } else { nav.replace(Route::Timeline {}); }
                }, ArrowLeft {} span { "뒤로" } }
            }
            Link { to: Route::SearchPage { query: Default::default() }, aria_label: "검색", title: "검색", class: nav_class(active == "search"),
                aria_current: (active == "search").then_some("page"), onclick: follow, Search {} span { "검색" } }
            Link { to: Route::Bookmarks {}, aria_label: Message::Bookmarks.text(), title: Message::Bookmarks.text(),
                class: nav_class(active == "bookmarks"), aria_current: (active == "bookmarks").then_some("page"),
                onclick: follow, Bookmark {} span { {Message::Bookmarks.text()} } }
            crate::ui::composer::publishing::PublicationQueue { menu_trigger }
        }
    }
}

#[component]
pub(super) fn AdminLink(#[props(default)] on_navigate: Option<EventHandler<()>>) -> Element {
    let state = use_context::<AppState>();
    let follow = move |_| {
        if let Some(close) = on_navigate {
            close.call(());
        }
    };
    rsx! {
        if state.account.read().as_ref().is_some_and(|account| account.is_admin) {
            Link { to: Route::Admin { query: Default::default() }, aria_label: "서버 관리", title: "서버 관리",
                class: "nav-item", onclick: follow, ShieldCheck {} span { "서버 관리" } }
        }
    }
}

#[component]
pub(super) fn SettingsLink(
    active: bool,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
) -> Element {
    let settings_label = Message::SettingsHeading.text();
    rsx! {
        Link { to: Route::Settings { section: SettingsSection::Profile }, aria_label: &settings_label, title: &settings_label,
            class: nav_class(active), aria_current: active.then_some("page"),
            onclick: move |_| { if let Some(close) = on_navigate { close.call(()); } },
            Settings2 {} span { "{settings_label}" } }
    }
}

fn nav_class(active: bool) -> &'static str {
    if active {
        "nav-item active"
    } else {
        "nav-item"
    }
}

#[component]
pub(super) fn ConnectionStatus() -> Element {
    let state = use_context::<AppState>();
    let connected = (state.live)() == "실시간 연결됨";
    rsx! {
        p { class: "connection-status", role: "status", title: "{state.live}",
            span { class: if connected { "connection-icon connected" } else { "connection-icon" }, aria_hidden: "true",
                if connected { Activity {} } else { X {} }
            }
            span { "{state.live}" }
        }
    }
}

#[component]
pub(super) fn ModeSwitch(change_mode: EventHandler<DisplayMode>) -> Element {
    let state = use_context::<AppState>();
    let mode = (state.mode)();
    let mode_busy = state.mode_write.pending();
    let (next, switch_label) = match mode {
        DisplayMode::Deck => (DisplayMode::Single, Message::SwitchToSingle.text()),
        DisplayMode::Single => (DisplayMode::Deck, Message::SwitchToDeck.text()),
    };
    rsx! {
        div { class: "mode-switch sidebar-mode-switch", role: "group", aria_label: "화면 모드",
            button { class: if mode == DisplayMode::Single { "selected" } else { "" }, title: "1칼럼", aria_label: "1칼럼 보기", aria_pressed: mode == DisplayMode::Single, disabled: mode_busy, onclick: move |_| change_mode.call(DisplayMode::Single), PanelTop {} span { "1칼럼" } }
            button { class: if mode == DisplayMode::Deck { "selected" } else { "" }, title: "덱", aria_label: "덱 보기", aria_pressed: mode == DisplayMode::Deck, disabled: mode_busy, onclick: move |_| change_mode.call(DisplayMode::Deck), Columns3 {} span { "덱" } }
            button { class: "rail-mode-toggle", r#type: "button", title: &switch_label, aria_label: &switch_label,
                disabled: mode_busy, onclick: move |_| change_mode.call(next),
                if mode == DisplayMode::Deck { Columns3 {} } else { PanelTop {} }
            }
        }
    }
}

#[component]
pub(super) fn ComposeLauncher() -> Element {
    let state = use_context::<AppState>();
    let origin = use_global_publication_origin();
    let mut opener = use_signal(|| None::<std::rc::Rc<MountedData>>);
    rsx! {
        button { class: "button button-primary compose-launch", title: "새 글 쓰기", aria_label: "새 글 쓰기",
            aria_haspopup: "dialog", r#type: "button", disabled: !(state.interactive)(),
            onmounted: move |event| opener.set(Some(event.data())),
            onclick: move |_| state.open_composer(None, opener.peek().clone(), origin()),
            PencilLine {} span { "새 글 쓰기" }
        }
    }
}

#[component]
pub(in crate::ui) fn LogoutButton(
    #[props(default)] navigation: bool,
    #[props(default)] confirm: bool,
) -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        button { r#type: "button", class: if navigation { "nav-item" } else { "button button-quiet" }, disabled: busy(),
            aria_label: if busy() { "로그아웃 중" } else { "로그아웃" }, title: "로그아웃",
            onclick: move |_| {
                if confirm && !confirm_logout() { return; }
                busy.set(true);
                error.set(None);
                dioxus::core::spawn_forever(async move {
                    match api::auth::logout().await {
                        Ok(()) => state.set_account(None),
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

fn confirm_logout() -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        web_sys::window().is_some_and(|window| {
            window
                .confirm_with_message(&Message::LogoutConfirm.text())
                .unwrap_or(false)
        })
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        false
    }
}
