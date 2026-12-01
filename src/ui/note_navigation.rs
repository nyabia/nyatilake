use super::Route;
use crate::models::note_path_id;
use dioxus::prelude::*;

/// This deployment's host[:port], used to recognize `@user@ourhost` as local.
pub(crate) fn local_domain() -> String {
    #[cfg(feature = "server")]
    {
        url::Url::parse(&crate::server::config().public_url)
            .map(|url| url[url::Position::BeforeHost..url::Position::AfterPort].to_owned())
            .unwrap_or_default()
    }
    #[cfg(all(not(feature = "server"), feature = "web", target_arch = "wasm32"))]
    {
        web_sys::window()
            .and_then(|window| window.location().host().ok())
            .unwrap_or_default()
    }
    #[cfg(not(any(feature = "server", all(feature = "web", target_arch = "wasm32"))))]
    String::new()
}

/// Profile route for a handle (bare local username or full `user@host`). Inside the
/// app this keeps SPA navigation with column placement; public pages route to the
/// standalone profile.
pub(crate) fn profile_link(handle: String) -> Route {
    if try_consume_context::<NotePlacement>().is_some() {
        Route::AppProfile { username: handle }
    } else {
        Route::ProfilePage { username: handle }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Column {
    #[default]
    Home,
    Local,
    Social,
    Notifications,
}

impl Column {
    pub const ALL: [Self; 4] = [Self::Home, Self::Local, Self::Social, Self::Notifications];

    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Local => "local",
            Self::Social => "social",
            Self::Notifications => "notifications",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "홈",
            Self::Local => "로컬",
            Self::Social => "소셜",
            Self::Notifications => "알림",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Workspace {
    #[default]
    Timeline,
    Search,
    Bookmarks,
    Profile(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct NotePlacement {
    pub column: Column,
    pub deck_cell: Option<String>,
    pub from: Workspace,
}

pub(super) fn use_note_link(id: String, public_id: String) -> (Route, EventHandler<MouseEvent>) {
    let placement = try_use_context::<NotePlacement>();
    let current = use_route::<Route>();
    let moves_column = placement
        .as_ref()
        .is_some_and(|placement| *placement != current_placement().unwrap_or_default());
    let route = match &placement {
        Some(_) => Route::AppNote {
            id: note_path_id(&id),
        },
        None => Route::NotePage { id: public_id },
    };
    let nav = navigator();
    let target = route.clone();
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let history = try_use_context::<std::rc::Rc<browser::NoteHistory>>();
    let open = EventHandler::new(move |_| {
        if target != current || moves_column {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            if let Some(history) = &history {
                history.pending.set(placement.clone());
            }
            nav.push(target.clone());
        }
    });
    (route, open)
}

pub(super) fn current_placement() -> Option<NotePlacement> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(history) = try_use_context::<std::rc::Rc<browser::NoteHistory>>() {
        return history.placement();
    }
    None
}

pub(super) fn use_note_history() {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_hook(|| {
        let history = std::rc::Rc::new(browser::NoteHistory::new());
        provide_context(history.clone());
        dioxus::history::provide_history_context(history);
    });
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser {
    use super::{Column, NotePlacement, Workspace};
    use dioxus::history::{history, History};
    use std::{cell::Cell, rc::Rc, sync::Arc};
    use web_sys::{js_sys, wasm_bindgen::JsValue, Window};

    pub(super) struct NoteHistory {
        inner: Rc<dyn History>,
        window: Window,
        session: f64,
        pub pending: Cell<Option<NotePlacement>>,
    }

    impl NoteHistory {
        pub fn new() -> Self {
            Self {
                inner: history(),
                window: web_sys::window().expect("browser window"),
                session: js_sys::Math::random(),
                pending: Cell::new(None),
            }
        }

        fn state(&self) -> js_sys::Array {
            self.window
                .history()
                .and_then(|history| history.state())
                .ok()
                .filter(js_sys::Array::is_array)
                .map_or_else(js_sys::Array::new, |state| js_sys::Array::from(&state))
        }

        fn append_placement(&self, state: &js_sys::Array, placement: Option<NotePlacement>) {
            if let Some(NotePlacement { column, deck_cell, from }) = placement {
                state.push(&JsValue::from(self.session));
                state.push(&JsValue::from(column as u32));
                let kind = match &from {
                    Workspace::Timeline => 0,
                    Workspace::Search => 1,
                    Workspace::Bookmarks => 2,
                    Workspace::Profile(_) => 3,
                };
                state.push(&JsValue::from(kind));
                if let Workspace::Profile(username) = from {
                    state.push(&JsValue::from(username));
                }
                if let Some(cell) = deck_cell {
                    state.set(6, JsValue::from(cell));
                }
            }
        }

        pub fn placement(&self) -> Option<NotePlacement> {
            let state = self.state();
            if state.get(2).as_f64()? != self.session {
                return None;
            }
            let column = Column::ALL.get(state.get(3).as_f64()? as usize).copied()?;
            let from = match state.get(4).as_f64()? as u32 {
                0 => Workspace::Timeline,
                1 => Workspace::Search,
                2 => Workspace::Bookmarks,
                3 => Workspace::Profile(state.get(5).as_string()?),
                _ => return None,
            };
            Some(NotePlacement {
                column,
                deck_cell: state.get(6).as_string(),
                from,
            })
        }
    }

    impl History for NoteHistory {
        fn current_route(&self) -> String {
            self.inner.current_route()
        }

        fn current_prefix(&self) -> Option<String> {
            self.inner.current_prefix()
        }

        fn go_back(&self) {
            self.inner.go_back();
        }

        fn go_forward(&self) {
            self.inner.go_forward();
        }

        fn updater(&self, callback: Arc<dyn Fn() + Send + Sync>) {
            self.inner.updater(callback);
        }

        fn external(&self, url: String) -> bool {
            self.inner.external(url)
        }

        fn replace(&self, path: String) {
            let _ = self.pending.take();
            self.inner.replace(path);
        }

        fn push(&self, path: String) {
            let placement = self.pending.take();
            if path == self.current_route()
                && placement
                    .as_ref()
                    .is_none_or(|next| *next == self.placement().unwrap_or_default())
            {
                return;
            }
            if placement.is_none() && self.placement().is_none() {
                self.inner.push(path);
                return;
            }
            let Ok(history) = self.window.history() else {
                return;
            };
            // Dioxus restores window scroll from the first two array entries on popstate.
            let previous = self.state();
            previous.set(0, JsValue::from(self.window.scroll_x().unwrap_or_default()));
            previous.set(1, JsValue::from(self.window.scroll_y().unwrap_or_default()));
            let _ = history.replace_state_with_url(&previous, "", None);
            let next = js_sys::Array::of2(&JsValue::from(0), &JsValue::from(0));
            self.append_placement(&next, placement);
            let url = self.current_prefix().unwrap_or_default() + &path;
            if history.push_state_with_url(&next, "", Some(&url)).is_ok() {
                self.window.scroll_to_with_x_and_y(0.0, 0.0);
            }
        }
    }
}

#[component]
pub(super) fn NoteLink(
    id: String,
    public_id: Option<String>,
    #[props(into)] class: String,
    #[props(into)] title: Option<String>,
    #[props(into)] aria_label: Option<String>,
    children: Element,
) -> Element {
    let public_id = public_id.unwrap_or_else(|| note_path_id(&id));
    let (to, open) = use_note_link(id, public_id);
    rsx! { Link { to, class, title, aria_label, onclick_only: true, onclick: open, {children} } }
}

pub(super) fn card_body_clicked(event: &MouseEvent) -> bool {
    if !event.modifiers().is_empty()
        || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary)
    {
        return false;
    }
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;

        let selection = web_sys::window().and_then(|window| window.get_selection().ok().flatten());
        let target = event
            .data()
            .try_as_web_event()
            .and_then(|event| event.dyn_into::<web_sys::MouseEvent>().ok())
            .and_then(|event| event.target())
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok());
        selection.is_none_or(|selection| selection.is_collapsed())
            && target.is_some_and(|target| {
                !matches!(
                    target.closest("a, button, input, textarea, select, summary, label, video, audio, [role=button], .note-action-popover, .composer, .inline-confirm, [contenteditable]"),
                    Ok(Some(_))
                )
            })
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    false
}
