use super::{Avatar, ErrorNotice};
use crate::{
    api,
    models::Account,
    ui::{note_navigation::Column, pages::ColumnIcon, AppState, Route},
};
use dioxus::prelude::*;
use lucide_dioxus::{LogOut, UserRound};

#[derive(Clone, Copy)]
pub(in crate::ui) struct MobileColumns {
    pub current: Signal<Column>,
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
                button { r#type: "button", aria_pressed: timeline && (tabs.current)() == column,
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
pub(super) fn AccountMenu(account: Account) -> Element {
    let nav = navigator();
    rsx! {
        button { class: "mobile-account-trigger", r#type: "button", aria_label: "내 계정 메뉴", title: "내 계정 메뉴",
            "popovertarget": "mobile-account-menu", Avatar { account: account.clone() }
        }
        div { id: "mobile-account-menu", popover: "auto", aria_label: "내 계정",
            button { r#type: "button", class: "button button-quiet", "popovertarget": "mobile-account-menu", "popovertargetaction": "hide",
                onclick: move |_| { nav.push(Route::AppProfile { username: account.username.clone() }); }, UserRound {} "프로필"
            }
            LogoutButton {}
        }
    }
}

#[component]
pub(in crate::ui) fn LogoutButton() -> Element {
    let state = use_context::<AppState>();
    let nav = navigator();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        button { r#type: "button", class: "button button-quiet", disabled: busy(),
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
            }, LogOut {} if busy() { "로그아웃 중" } else { "로그아웃" }
        }
        if let Some(message) = error() { ErrorNotice { message } }
    }
}
