use super::Route;
use crate::models::note_id::note_path_id;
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
    Global,
}

impl From<crate::models::feed::FeedKind> for Column {
    fn from(feed: crate::models::feed::FeedKind) -> Self {
        use crate::models::feed::FeedKind;
        match feed {
            FeedKind::Home => Self::Home,
            FeedKind::Local => Self::Local,
            FeedKind::Social => Self::Social,
            FeedKind::Global => Self::Global,
        }
    }
}

impl Column {
    // Browser history stores the enum ordinal; append new columns here.
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    const HISTORY: [Self; 5] = [
        Self::Home,
        Self::Local,
        Self::Social,
        Self::Notifications,
        Self::Global,
    ];
    pub const ALL: [Self; 5] = [
        Self::Home,
        Self::Local,
        Self::Social,
        Self::Global,
        Self::Notifications,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Local => "local",
            Self::Social => "social",
            Self::Global => "global",
            Self::Notifications => "notifications",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "홈",
            Self::Local => "로컬",
            Self::Social => "소셜",
            Self::Global => "글로벌",
            Self::Notifications => "알림",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Workspace {
    #[default]
    Timeline,
    Search(super::search::SearchQuery),
    Bookmarks(Option<String>),
    Profile(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct NotePlacement {
    pub column: Column,
    pub deck_cell: Option<String>,
    pub from: Workspace,
}

impl NotePlacement {
    pub(super) fn timeline_column(&self) -> Option<Column> {
        (self.from == Workspace::Timeline).then_some(self.column)
    }
}

pub(super) fn use_note_link(id: String, public_id: String) -> (Route, EventHandler<MouseEvent>) {
    let placement = try_use_context::<NotePlacement>();
    let current = use_route::<Route>();
    let moves_column = placement
        .as_ref()
        .is_some_and(|placement| *placement != current_placement().unwrap_or_default());
    let route = match &placement {
        Some(_) => Route::AppNote { id },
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

/// Capture the history entry now, but consume its jump only when the target mounts.
pub(super) fn notification_jump() -> impl Fn() -> bool + Clone {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let history = try_use_context::<std::rc::Rc<browser::NoteHistory>>();
    move || {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(history) = &history {
            return history.take_notification_jump();
        }
        false
    }
}

#[derive(Clone, Copy)]
pub(super) struct NoteScrollInteracted(pub Signal<bool>);

pub(super) fn current_placement() -> Option<NotePlacement> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(history) = try_use_context::<std::rc::Rc<browser::NoteHistory>>() {
        return history.placement();
    }
    None
}

pub(super) fn settings_has_app_origin() -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(history) = try_use_context::<std::rc::Rc<browser::NoteHistory>>() {
        return history.settings_from_app();
    }
    false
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
    use super::{Column, NotePlacement, Route, Workspace};
    use dioxus::history::{history, History};
    use std::{cell::Cell, rc::Rc, sync::Arc};
    use web_sys::{js_sys, wasm_bindgen::JsValue, Window};

    // Indices 0–1 belong to Dioxus scroll restoration, 2–6 to note placement.

    const SETTINGS_ENTRY: u32 = 7;

    fn is_settings(path: &str) -> bool {
        path.starts_with("/settings") && matches!(path.parse::<Route>(), Ok(Route::Settings { .. }))
    }

    fn is_app(path: &str) -> bool {
        matches!(
            path.parse::<Route>(),
            Ok(Route::Timeline {}
                | Route::SearchPage { .. }
                | Route::Bookmarks {}
                | Route::BookmarkFolder { .. }
                | Route::Notifications {}
                | Route::Widgets {}
                | Route::AppNote { .. }
                | Route::AppProfile { .. })
        )
    }

    pub(super) struct NoteHistory {
        inner: Rc<dyn History>,
        window: Window,
        session: f64,
        pub pending: Cell<Option<NotePlacement>>,
        notification_jump: std::cell::RefCell<Option<String>>,
    }

    impl NoteHistory {
        pub fn new() -> Self {
            Self {
                inner: history(),
                window: web_sys::window().expect("browser window"),
                session: js_sys::Math::random(),
                pending: Cell::new(None),
                notification_jump: std::cell::RefCell::new(None),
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

        pub(super) fn take_notification_jump(&self) -> bool {
            let mut jump = self.notification_jump.borrow_mut();
            if jump.as_deref() == Some(self.inner.current_route().as_str()) {
                jump.take();
                true
            } else {
                false
            }
        }

        pub(super) fn settings_from_app(&self) -> bool {
            self.state().get(SETTINGS_ENTRY).as_f64() == Some(self.session)
        }

        fn stamp_settings_entry(&self, state: &js_sys::Array) {
            state.set(SETTINGS_ENTRY, JsValue::from(self.session));
        }

        fn append_placement(&self, state: &js_sys::Array, placement: Option<NotePlacement>) {
            if let Some(NotePlacement {
                column,
                deck_cell,
                from,
            }) = placement
            {
                state.push(&JsValue::from(self.session));
                state.push(&JsValue::from(column as u32));
                let kind = match &from {
                    Workspace::Timeline => 0,
                    Workspace::Search(_) => 1,
                    Workspace::Bookmarks(_) => 2,
                    Workspace::Profile(_) => 3,
                };
                state.push(&JsValue::from(kind));
                match from {
                    Workspace::Profile(username) => {
                        state.push(&JsValue::from(username));
                    }
                    Workspace::Search(query) => {
                        state.push(&JsValue::from(Route::SearchPage { query }.to_string()));
                    }
                    Workspace::Bookmarks(Some(folder)) => {
                        state.push(&JsValue::from(folder));
                    }
                    _ => {}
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
            let column = Column::HISTORY
                .get(state.get(3).as_f64()? as usize)
                .copied()?;
            let from = match state.get(4).as_f64()? as u32 {
                0 => Workspace::Timeline,
                1 => {
                    let Route::SearchPage { query } = state.get(5).as_string()?.parse().ok()?
                    else {
                        return None;
                    };
                    Workspace::Search(query)
                }
                2 => Workspace::Bookmarks(state.get(5).as_string()),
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
            let mut route = self.inner.current_route();
            // Keep the invite fragment in the browser, outside the router's canonical route.
            if route.contains('#') && route.split(['?', '#']).next() == Some("/signup") {
                route.truncate("/signup".len());
            }
            route
        }

        fn current_prefix(&self) -> Option<String> {
            self.inner.current_prefix()
        }

        fn go_back(&self) {
            self.notification_jump.borrow_mut().take();
            self.inner.go_back();
        }

        fn go_forward(&self) {
            self.notification_jump.borrow_mut().take();
            self.inner.go_forward();
        }

        fn updater(&self, callback: Arc<dyn Fn() + Send + Sync>) {
            self.inner.updater(callback);
        }

        fn external(&self, url: String) -> bool {
            self.inner.external(url)
        }

        fn replace(&self, path: String) {
            self.notification_jump.borrow_mut().take();
            let _ = self.pending.take();
            let keep_origin = is_settings(&path) && self.settings_from_app();
            self.inner.replace(path);
            if keep_origin {
                let state = self.state();
                self.stamp_settings_entry(&state);
                if let Ok(history) = self.window.history() {
                    let _ = history.replace_state_with_url(&state, "", None);
                }
            }
        }

        fn push(&self, path: String) {
            let placement = self.pending.take();
            let current = self.inner.current_route();
            let to_settings = is_settings(&path);
            if to_settings && is_settings(&current) {
                if path != current {
                    self.replace(path);
                }
                return;
            }

            if path == current
                && placement
                    .as_ref()
                    .is_none_or(|next| *next == self.placement().unwrap_or_default())
            {
                return;
            }
            *self.notification_jump.borrow_mut() = placement
                .as_ref()
                .filter(|place| place.timeline_column() == Some(Column::Notifications))
                .map(|_| path.clone());
            let settings_from_app = to_settings && is_app(&current);
            let preserving_settings_entry = is_settings(&current) && self.settings_from_app();
            if !settings_from_app
                && !preserving_settings_entry
                && placement.is_none()
                && self.placement().is_none()
            {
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
            if settings_from_app {
                self.stamp_settings_entry(&next);
            }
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
    #[props(default)] permalink: bool,
    children: Element,
) -> Element {
    let public_id = public_id.unwrap_or_else(|| note_path_id(&id));
    let (to, open) = use_note_link(id, public_id);
    rsx! { Link { to, class, title, aria_label, onclick_only: true, onclick: open, "data-note-shortcut": permalink.then_some("open"), {children} } }
}

#[derive(Clone, Copy, Default)]
pub(super) struct CardPress {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    touch: bool,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    clearing_selection: bool,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn selecting_text() -> bool {
    web_sys::window()
        .and_then(|window| window.get_selection().ok().flatten())
        .is_some_and(|selection| !selection.is_collapsed())
}

impl CardPress {
    pub(super) fn start(_event: &PointerEvent) -> Self {
        // A click that clears a selection reaches onclick after it has collapsed.
        Self {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            touch: _event.pointer_type() == "touch",
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            clearing_selection: selecting_text(),
        }
    }

    pub(super) fn opens_note(self, event: &MouseEvent) -> bool {
        if !event.modifiers().is_empty()
            || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary)
        {
            return false;
        }
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            use dioxus::web::WebEventExt;
            use web_sys::wasm_bindgen::JsCast;

            if self.clearing_selection || selecting_text() {
                return false;
            }
            let target = event
                .data()
                .try_as_web_event()
                .and_then(|event| event.dyn_into::<web_sys::MouseEvent>().ok())
                .and_then(|event| event.target())
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok());
            target.is_some_and(|target| {
                (self.touch || matches!(target.closest(".note-body"), Ok(None)))
                    && matches!(target.closest("a, button, input, textarea, select, summary, label, video, audio, dialog, [role=button], .shared-note, .note-action-popover, .composer, .inline-confirm, .note-poll, [contenteditable]"), Ok(None))
            })
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        false
    }
}
