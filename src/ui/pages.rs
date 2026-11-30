use super::{
    feed::{FeedColumn, NotificationsColumn},
    i18n::{account_form_title, Message},
    note_navigation::{Column, NotePlacement, Workspace},
    profile_header::{ProfileHeader, ProfileLookupError},
    public_note::PublicNoteCard,
    shared::*,
    AppState, Route,
};
use crate::{api, models::*};
use dioxus::prelude::Link;
use dioxus::prelude::*;
use lucide_dioxus::*;

#[component]
pub fn Landing() -> Element {
    let state = use_context::<AppState>();
    let signed_in = (state.account)().is_some();
    let site_result = use_site_info()();
    let site_failed = matches!(site_result, Some(Err(_)));
    let site = site_result.and_then(Result::ok).unwrap_or_default();
    let title = if site.name.trim().is_empty() {
        "NyatiLake".to_string()
    } else {
        site.name.clone()
    };
    rsx! {
        document::Title { "{title}" }
        if !site.description.trim().is_empty() { document::Meta { name: "description", content: site.description.clone() } }
        main { class: "landing-main",
            section { class: "landing-hero", aria_labelledby: "landing-title",
                div { class: "landing-hero-copy",
                    h1 { id: "landing-title", "{title}" }
                    if !site.description.trim().is_empty() {
                        p { class: "server-intro", "{site.description}" }
                    }
                    if site_failed {
                        p { class: "landing-info-error", role: "status", {Message::LandingSiteError.text()} }
                    }
                    div { class: "landing-actions",
                        if signed_in {
                            Link { to: Route::Timeline {}, class: "button button-primary landing-action", {Message::OpenApp.text()} ArrowUpRight {} }
                        } else if site.initial_setup || site.registration_open {
                            Link { to: Route::Signup {}, class: "button button-primary landing-action",
                                {if site.initial_setup { Message::InitialSetup } else { Message::Signup }.text()} ArrowRight {}
                            }
                            Link { to: Route::Login {}, class: "button landing-action", {Message::Login.text()} }
                        } else {
                            Link { to: Route::Login {}, class: "button button-primary landing-action", {Message::Login.text()} ArrowRight {} }
                        }
                    }
                    div { class: "landing-product",
                        p { class: "landing-attribution",
                            a { href: site.software_url.clone(), {Message::LandingAttribution.text()} }
                        }
                        p { {Message::LandingProductIntro.text()} }
                    }
                }
                img { class: "landing-landscape", src: asset!("/assets/lake-shore.webp"), alt: "" }
            }
            section { class: "public-preview", aria_labelledby: "landing-preview-title",
                header { class: "preview-heading",
                    h2 { id: "landing-preview-title", {Message::PublicPreviewTitle.text()} }
                    if !signed_in {
                        Link { to: Route::Timeline {}, class: "public-home-link", {Message::PublicTimelineLink.text()} }
                    }
                }
                SuspenseBoundary { fallback: |_| rsx! { Loading { label: Message::PublicPreviewLoading.text() } }, PublicPreview { limit: 2 } }
            }
        }
    }
}

#[component]
fn PublicPreview(limit: usize) -> Element {
    let mut content = use_server_future(api::public_preview)?;
    let Some(preview) = content() else {
        return rsx! { Loading { label: Message::PublicPreviewLoading.text() } };
    };
    rsx! {
        match preview {
            Ok(page) => rsx! {
                if page.items.is_empty() {
                    div { class: "preview-empty", p { {Message::PublicPreviewEmpty.text()} } }
                } else {
                    div { class: "preview-notes",
                        for note in page.items.into_iter().take(limit) { PublicNoteCard { key: "{note.id}", note } }
                    }
                }
            },
            Err(_) => rsx! {
                div { class: "preview-error", role: "alert",
                    p { {Message::PublicPreviewError.text()} }
                    button { class: "button button-small", onclick: move |_| content.restart(), RefreshCw {} {Message::PublicPreviewRetry.text()} }
                }
            },
        }
    }
}

type SignupInvitationCheck = Option<Result<Option<String>, Message>>;

fn use_signup_invitation(joining: bool) -> Signal<SignupInvitationCheck> {
    let status = use_signal(|| None);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use std::{cell::RefCell, rc::Rc};
        use web_sys::wasm_bindgen::{closure::Closure, JsCast};

        let update = use_callback(move |()| update_signup_invitation(status));

        let listener = use_hook(|| Rc::new(RefCell::new(None::<Closure<dyn FnMut()>>)));
        let cleanup = listener.clone();
        use_drop(move || {
            if let (Some(window), Some(callback)) = (web_sys::window(), cleanup.borrow_mut().take())
            {
                let _ = window.remove_event_listener_with_callback(
                    "hashchange",
                    callback.as_ref().unchecked_ref(),
                );
            }
        });

        use_effect(move || {
            if !joining || listener.borrow().is_some() {
                return;
            }
            let Some(window) = web_sys::window() else {
                return;
            };
            update.call(());
            let callback = Closure::wrap(Box::new(move || update.call(())) as Box<dyn FnMut()>);
            if window
                .add_event_listener_with_callback("hashchange", callback.as_ref().unchecked_ref())
                .is_ok()
            {
                *listener.borrow_mut() = Some(callback);
            }
        });
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = joining;
    status
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn update_signup_invitation(mut status: Signal<SignupInvitationCheck>) {
    fn fragment() -> Option<String> {
        web_sys::window()?.location().hash().ok().and_then(|hash| {
            hash.strip_prefix('#')
                .filter(|token| !token.is_empty())
                .map(str::to_owned)
        })
    }
    let Some(token) = fragment() else {
        status.set(Some(Ok(None)));
        return;
    };
    status.set(None);
    spawn(async move {
        let result = api::check_signup_invitation(token.clone()).await;
        if fragment().as_ref() == Some(&token) {
            status.set(Some(match result {
                Ok(true) => Ok(Some(token)),
                Ok(false) => Err(Message::SignupInvitationUnavailable),
                Err(_) => Err(Message::SignupInvitationCheckFailed),
            }));
        }
    });
}

#[component]
pub fn AccountForm(joining: bool) -> Element {
    let mut info = use_site_info();
    let site_info = info();
    let loading_site = site_info.is_none();
    let site_failed = matches!(site_info, Some(Err(_)));
    let site = site_info.and_then(Result::ok).unwrap_or_default();

    let site_name = if site.name.trim().is_empty() {
        "NyatiLake"
    } else {
        &site.name
    };

    let initial_setup = site.initial_setup;
    let action = if joining && initial_setup {
        Message::InitialSetup
    } else if joining {
        Message::Signup
    } else {
        Message::Login
    };
    let title = account_form_title(site_name, action);
    let heading = action.text();

    let mut state = use_context::<AppState>();
    let signed_in = (state.account)().is_some();
    let nav = navigator();
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let invitation = use_signup_invitation(joining);

    let invitation = invitation.read();
    let token = invitation
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned()
        .flatten();

    if joining && signed_in {
        return rsx! {
            document::Title { "{title}" }
            main { class: "login-main", section { class: "login-card",
                h1 { "{site_name}" }
                Link { to: Route::Timeline {}, class: "button button-primary", {Message::OpenApp.text()} }
            } }
        };
    }
    if joining && (loading_site || ((state.interactive)() && invitation.is_none())) {
        return rsx! { main { class: "login-main", section { class: "login-card", aria_busy: true, h1 { "{heading}" } } } };
    }
    if joining
        && (invitation.as_ref().is_some_and(Result::is_err)
            || (!initial_setup && !site.registration_open && token.is_none()))
    {
        let message = invitation
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .copied()
            .unwrap_or(if site_failed {
                Message::LandingSiteError
            } else {
                Message::SignupClosed
            });
        return rsx! {
            document::Title { "{title}" }
            main { class: "login-main", section { class: "login-card",
                h1 { "{heading}" }
                p { {message.text()} }
                Link { to: Route::Login {}, class: "public-home-link", {Message::Login.text()} }
            } }
        };
    }
    rsx! {
        document::Title { "{title}" }
        main { class: "login-main",
            form { class: "login-card", onsubmit: move |event| {
                event.prevent_default();
                let token = token.clone();
                if busy() {
                    return;
                }
                busy.set(true);
                error.set(None);
                let name = username().trim().trim_start_matches('@').to_owned();
                let pass = password();
                let otp = code();
                spawn(async move {
                    let result = if let Some(token) = token {
                        api::signup_with_invitation(name, pass, token).await
                    } else if joining {
                        api::signup(name, pass).await
                    } else {
                        api::login(name, pass, (!otp.is_empty()).then_some(otp)).await
                    };
                    match result {
                        Ok(account) => {
                            password.set(String::new());
                            code.set(String::new());
                            if let Some(Ok(site)) = info.write().as_mut() {
                                site.initial_setup = false;
                            }
                            let account_id = account.id.clone();
                            state.set_account(Some(account));
                            let viewer_revision = *state.viewer_revision.peek();
                            let visibility_epoch = *state.default_visibility_epoch.peek();
                            if let Ok(settings) = api::settings().await {
                                if settings.account.id == account_id
                                    && viewer_revision == *state.viewer_revision.peek()
                                {
                                    state.apply_settings(settings, visibility_epoch);
                                }
                            }
                            if joining {
                                nav.replace(Route::Timeline {});
                            } else {
                                nav.push(Route::Timeline {});
                            }
                        }
                        Err(err) => {
                            error.set(Some(err.to_string()));
                            if joining && initial_setup {
                                if let Ok(site) = api::site_info().await {
                                    info.set(Some(Ok(site)));
                                }
                            }
                        }
                    }
                    busy.set(false);
                });
            },
                h1 { "{heading}" }
                if joining && initial_setup {
                    p { class: "section-description", {Message::InitialSetupHint.text()} }
                }
                div { class: "login-field",
                    label { r#for: "username", {Message::LoginUsername.text()} }
                    div { class: "input-prefix", span { aria_hidden: "true", "@" } input { id: "username", autocomplete: "username", autofocus: true, required: true, value: "{username}", disabled: busy(), oninput: move |event| username.set(event.value()) } }
                }
                div { class: "login-field",
                    label { r#for: "password", {Message::LoginPassword.text()} }
                    input { id: "password", r#type: "password", autocomplete: if joining { "new-password" } else { "current-password" }, required: true, aria_describedby: joining.then_some("signup-password-hint"), value: "{password}", disabled: busy(), oninput: move |event| password.set(event.value()) }
                }
                if joining {
                    p { id: "signup-password-hint", class: "section-description", {Message::SignupPasswordHint.text()} }
                } else { Disclosure { class: "login-otp", label: Message::LoginOtpToggle.text(),
                    input { id: "otp", aria_label: Message::LoginOtpLabel.text(), placeholder: Message::LoginOtpPlaceholder.text(), inputmode: "numeric", autocomplete: "one-time-code", maxlength: 6, value: "{code}", disabled: busy(), oninput: move |event| code.set(event.value()) }
                } }
                if let Some(message) = error() { ErrorNotice { message } }
                button { r#type: "submit", class: "button button-primary login-submit", disabled: busy(), if busy() { LoaderCircle { class: "loading-icon" } {if joining { Message::SignupBusy } else { Message::LoginSubmitting }.text()} } else { "{heading}" ArrowRight {} } }
                if !joining && !signed_in && (initial_setup || site.registration_open) {
                    Link { to: Route::Signup {}, class: "public-home-link",
                        {if initial_setup { Message::InitialSetup } else { Message::Signup }.text()}
                    }
                }
            }
        }
    }
}

fn scroll_deck_to(element: Option<std::rc::Rc<MountedData>>, index: usize) {
    if let Some(element) = element {
        spawn(async move {
            if let (Ok(size), Ok(rect), Ok(offset)) = (
                element.get_scroll_size().await,
                element.get_client_rect().await,
                element.get_scroll_offset().await,
            ) {
                let x = (size.width - rect.size.width).max(0.0) * index as f64
                    / (Column::ALL.len() - 1) as f64;
                let _ = element
                    .scroll(
                        dioxus::html::geometry::PixelsVector2D::new(x, offset.y),
                        ScrollBehavior::Instant,
                    )
                    .await;
            }
        });
    }
}

fn use_timeline_shortcuts() {
    let mut listener = use_signal(|| None::<document::Eval>);
    use_effect(move || {
        listener.set(Some(document::eval(
            r#"
            const cardSelector = '.feed-page > .note-card[tabindex="-1"]';
            const editor = 'input, textarea, select, [role="textbox"], [role="searchbox"], [role="combobox"], [role="spinbutton"]';
            const visible = element => element?.getClientRects().length
                && getComputedStyle(element).visibility === 'visible';

            const keydown = event => {
                const { key } = event;
                if (key !== 'j' && key !== 'k' && key !== 'n') return;
                if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey
                    || event.shiftKey || event.isComposing || event.keyCode === 229) return;
                const target = event.target instanceof Element ? event.target : document.activeElement;
                if (target?.isContentEditable || target?.closest(editor)) return;

                const columns = document.querySelector('.feed-columns[data-shortcut-column]');
                if (!visible(columns) || columns.closest('[inert]')
                    || document.querySelector('dialog[open], :popover-open')
                    || Array.from(document.querySelectorAll('[aria-modal="true"]')).some(visible)) return;

                if (key === 'n') {
                    if (event.repeat) return;
                    const launcher = document.querySelector('button.compose-launch:not(:disabled)');
                    if (!visible(launcher)) return;
                    event.preventDefault();
                    launcher.click();
                    return;
                }

                const column = columns.dataset.shortcutColumn;
                const scroll = columns.querySelector(
                    '.feed-slot[data-column="' + column + '"]:not([hidden]) > .feed-slot-list:not([hidden]) .feed-scroll'
                );
                if (!visible(scroll)) return;
                const bounds = scroll.getBoundingClientRect();
                const viewport = columns.getBoundingClientRect();
                if (bounds.right <= viewport.left || bounds.left >= viewport.right) return;
                const top = bounds.top + scroll.clientTop;
                const bottom = top + scroll.clientHeight;
                const inView = rect => rect.bottom > top && rect.top < bottom;
                const cards = scroll.querySelectorAll(cardSelector);
                const active = target?.closest(cardSelector);
                const current = visible(active) && inView(active.getBoundingClientRect())
                    ? Array.prototype.indexOf.call(cards, active) : -1;
                const direction = key === 'j' ? 1 : -1;
                const start = current < 0 ? (direction > 0 ? -1 : cards.length) : current;
                for (let index = start + direction; index >= 0 && index < cards.length; index += direction) {
                    const next = cards[index];
                    if (!visible(next)) continue;
                    const rect = next.getBoundingClientRect();
                    if (current < 0 && !inView(rect)) continue;
                    event.preventDefault();
                    next.focus({ preventScroll: true });
                    if (rect.top < top || rect.bottom > bottom) {
                        const offset = rect.top < top || rect.height > scroll.clientHeight
                            ? rect.top - top : rect.bottom - bottom;
                        scroll.scrollBy({ top: offset, behavior: 'instant' });
                    }
                    break;
                }
            };
            document.addEventListener('keydown', keydown);
            try { await dioxus.recv(); }
            finally { document.removeEventListener('keydown', keydown); }
        "#,
        )));
    });
    use_drop(move || {
        if let Some(eval) = *listener.peek() {
            let _ = eval.send(());
        }
    });
}

#[component]
pub fn Timeline(
    deck: bool,
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    shown: bool,
) -> Element {
    let state = use_context::<AppState>();
    let notifications = matches!(use_route::<Route>(), Route::Notifications {});
    let first = if deck {
        state.deck_order.read().0[0]
    } else {
        Column::Home
    };
    let mut selected = use_signal(|| first);
    let mut deck_tab = use_signal(|| first);
    let mut columns = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let detail = note_id.is_some();
    let signed_in = (state.account)().is_some();
    let display_deck = deck && signed_in && !notifications;
    let order = if display_deck {
        (state.deck_order)()
    } else {
        super::deck_order::DeckOrder::default()
    };
    let target = placement
        .as_ref()
        .map_or(Column::Home, |place| place.column);
    let target = if deck && target == Column::Notifications {
        Column::Home
    } else {
        target
    };
    let list_column = if notifications {
        Column::Notifications
    } else {
        selected()
    };
    let shortcuts = shown && !detail && !notifications && signed_in && (state.interactive)();
    let shortcut_column = if display_deck { deck_tab() } else { list_column };
    let activate = use_callback(move |column: Column| {
        if display_deck && !detail && *deck_tab.peek() != column {
            deck_tab.set(column);
        }
    });
    use_timeline_shortcuts();
    let mut mobile = use_context::<MobileColumns>();
    use_effect(use_reactive(
        (&display_deck, &detail, &target, &shown, &order),
        move |(deck, detail, target, shown, order)| {
            if deck && shown {
                let column = if detail { target } else { *selected.peek() };
                deck_tab.set(column);
                scroll_deck_to(columns(), order.position(column));
            }
        },
    ));
    use_effect(use_reactive(
        (&shown, &detail, &notifications, &display_deck),
        move |(shown, detail, notices, deck)| {
            if !shown || detail || notices {
                return;
            }
            if let Some(column) = (mobile.requested)() {
                selected.set(column);
                if deck {
                    deck_tab.set(column);
                    scroll_deck_to(columns(), state.deck_order.read().position(column));
                }
                mobile.requested.set(None);
            } else {
                let active = if deck { deck_tab() } else { selected() };
                if *mobile.current.peek() != active {
                    mobile.current.set(active);
                }
            }
        },
    ));
    rsx! {
        if notifications {
            document::Title { "알림 · NyatiLake" }
        } else if shown && !detail {
            document::Title { "타임라인 · NyatiLake" }
        }
        if notifications && !signed_in {
            SignInPrompt {}
        } else if !signed_in && !detail {
            section { class: "public-preview guest-timeline", aria_labelledby: "guest-timeline-title",
                header { class: "preview-heading",
                    h1 { id: "guest-timeline-title", {Message::PublicPreviewTitle.text()} }
                    Link { to: Route::Login {}, class: "button button-primary", {Message::Login.text()} }
                }
                SuspenseBoundary { fallback: |_| rsx! { Loading { label: Message::PublicPreviewLoading.text() } }, PublicPreview { limit: 6 } }
            }
        } else {
            div { class: if notifications { "workspace notifications-mode" } else if display_deck { "workspace deck-mode" } else { "workspace single-mode" },
                style: (!shown).then_some("display:none"),
                if !notifications && signed_in && (deck || !detail) {
                    nav { class: "feed-tabs", aria_label: "타임라인 선택",
                        for column in order.0 {
                            button { key: "{column.key()}",
                                aria_label: column.label(), title: column.label(),
                                class: if (if deck { deck_tab() } else { selected() }) == column { "selected" } else { "" },
                                aria_pressed: (if deck { deck_tab() } else { selected() }) == column,
                                onclick: move |_| {
                                    if !detail { selected.set(column); }
                                    if deck {
                                        deck_tab.set(column);
                                        scroll_deck_to(columns(), order.position(column));
                                    }
                                },
                                ColumnIcon { column } "{column.label()}"
                            }
                        }
                    }
                }
                div { class: "feed-columns",
                    "data-shortcut-column": shortcuts.then(|| shortcut_column.key()),
                    onmounted: move |event| columns.set(Some(event.data())),
                    onscroll: move |event| {
                        let range = event.scroll_width() - event.client_width();
                        if display_deck && range > 0 {
                            let last = order.0.len() - 1;
                            let index = (event.scroll_left() * last as f64 / range as f64).round() as usize;
                            let column = order.0[index.min(last)];
                            if *deck_tab.peek() != column { deck_tab.set(column); }
                            if !detail && *selected.peek() != column { selected.set(column); }
                        }
                    },
                    for column in order.0 {
                        {let expanded = detail && column == target;
                        rsx! {
                            TimelineSlot { key: "{column.key()}", column, active: display_deck || if detail { expanded } else { list_column == column },
                                signed_in,
                                activate,
                                shown,
                                note_id: if expanded { note_id.clone() } else { None },
                                placement: expanded.then(|| placement.clone()).flatten(),
                            }
                        }}
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn ColumnIcon(column: Column) -> Element {
    match column {
        Column::Home => rsx! { House {} },
        Column::Local => rsx! { Globe {} },
        Column::Social => rsx! { Users {} },
        Column::Notifications => rsx! { Bell {} },
    }
}

#[component]
fn TimelineSlot(
    column: Column,
    active: bool,
    signed_in: bool,
    activate: EventHandler<Column>,
    shown: bool,
    note_id: Option<String>,
    placement: Option<NotePlacement>,
) -> Element {
    use_context_provider(|| NotePlacement {
        column,
        from: Workspace::Timeline,
    });
    let nav = navigator();
    let opened = note_id.is_some();
    let show_list = shown && active && !opened;
    let can_pop = placement.is_some();
    rsx! {
        div { class: "feed-slot", "data-column": column.key(), hidden: !active,
            onpointerdown: move |_| activate.call(column),
            onfocusin: move |_| activate.call(column),
            if signed_in {
                div { class: "feed-slot-list", hidden: opened,
                    match column {
                        Column::Home => rsx! { FeedColumn { active, shown: show_list, kind: FeedKind::Home } },
                        Column::Local => rsx! { FeedColumn { active, shown: show_list, kind: FeedKind::Local } },
                        Column::Social => rsx! { FeedColumn { active, shown: show_list, kind: FeedKind::Social } },
                        Column::Notifications => rsx! { NotificationsColumn { active, shown: show_list } },
                    }
                }
            }
            if let Some(id) = note_id {
                div { class: "feed-slot-detail",
                    section { class: "feed-column app-note-column", aria_label: "노트",
                        header { class: "app-note-header",
                            button { class: "back-link", aria_label: "뒤로", r#type: "button", onclick: move |_| {
                                if can_pop { nav.go_back(); }
                                else { nav.replace(Route::Timeline {}); }
                            },
                                ArrowLeft {} span { "노트" } span { class: "app-note-origin", ColumnIcon { column } "{column.label()}" }
                            }
                        }
                        for id in [id] {
                            div { key: "{id}", class: "feed-scroll app-note-scroll",
                                SuspenseBoundary { fallback: |_| rsx! { Loading {} },
                                    AppNoteDetail { id: note_db_id(&id), placement: placement.clone().unwrap_or_default() }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AppNoteDetail(id: String, placement: NotePlacement) -> Element {
    use_context_provider(|| placement);
    rsx! { NoteDetail { id } }
}

#[component]
pub fn NotePage(id: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page",
            Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} "타임라인으로" }
            for id in [id] {
                SuspenseBoundary { key: "{viewer}-{id}", fallback: |_| rsx! { Loading {} },
                    NoteDetail { id }
                }
            }
        }
    }
}

#[component]
fn NoteDetail(id: String) -> Element {
    let state = use_context::<AppState>();
    let initial_revision = use_hook(|| (*state.incoming.peek(), *state.revision.peek()));
    let fetch_id = id.clone();
    let initial = use_server_future(move || api::note_thread(fetch_id.clone()))?;

    let refreshed = use_resource(move || {
        let revision = ((state.incoming)(), (state.revision)());
        let id = id.clone();
        async move {
            if revision == initial_revision {
                None
            } else {
                Some((revision.0, api::note_thread(id).await))
            }
        }
    });

    let Some((verified_revision, result)) = refreshed()
        .flatten()
        .or_else(|| initial().map(|value| (initial_revision.0, value)))
    else {
        return rsx! { Loading {} };
    };

    match result {
        Err(err) => {
            commit_api_error(&err);
            rsx! { document::Title { "글을 볼 수 없어요 · NyatiLake" } document::Meta { name: "robots", content: "noindex" } ErrorNotice { message: format!("글을 불러오지 못했어요. {err}") } }
        }
        Ok(thread) if state.deleted_notes.read().contains(&thread.note.id) => {
            rsx! { document::Title { "삭제된 글 · NyatiLake" } document::Meta { name: "robots", content: "noindex" } ErrorNotice { message: "삭제된 글입니다." } }
        }
        Ok(thread) => {
            let displayed = if thread.note.pure_renote {
                available_renote_target(&thread.note, state)
            } else {
                Some(&thread.note)
            };
            let author = displayed.map_or(&thread.note.author, |note| &note.author);

            let title = format!("{}님의 글 · NyatiLake", author.display_name);
            let indexed = thread.note.visibility == Visibility::Public
                && displayed.is_some_and(|note| note.visibility == Visibility::Public);

            let share_description = displayed
                .filter(|note| {
                    note.visibility != Visibility::Specified
                        && thread.note.visibility != Visibility::Specified
                })
                .map(|note| {
                    note.cw
                        .as_deref()
                        .unwrap_or(&note.text)
                        .chars()
                        .take(160)
                        .collect::<String>()
                });
            let conversation = displayed.map(|note| (note.id.clone(), note.reply_count));
            rsx! {
                document::Title { "{title}" }
                if let Some(description) = share_description {
                    document::Meta { name: "description", content: description.clone() }
                    document::Meta { property: "og:title", content: title }
                    document::Meta { property: "og:description", content: description }
                }
                if !indexed { document::Meta { name: "robots", content: "noindex" } }
                div { class: "thread-content",
                    if let (Some(parent), Some(_)) = (thread.parent, &conversation) {
                        div { class: "thread-parent",
                            p { class: "thread-parent-label", Reply {} "답글을 남긴 글" }
                            PublicNoteCard { note: parent }
                        }
                    }
                    div { class: "thread-note", PublicNoteCard { note: thread.note, expanded: true } }
                    if let Some((note_id, reply_count)) = conversation {
                        section { class: "thread-replies", aria_labelledby: "replies-heading",
                            h2 { id: "replies-heading", class: "replies-heading detail-section-heading", "답글" }
                            ThreadReplies { key: "{note_id}", note_id, reply_count, initial: thread.replies, verified_revision }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ThreadReplies(
    note_id: String,
    reply_count: i64,
    initial: FeedPage,
    verified_revision: u64,
) -> Element {
    let state = use_context::<AppState>();
    let observed_id = note_id.clone();

    let current_count = use_memo(move || {
        state
            .changed_notes
            .read()
            .get(&observed_id)
            .map_or(reply_count, |note| note.reply_count)
    });
    let first = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(true)));

    let fetch_id = note_id.clone();
    let refreshed = use_resource(move || {
        let count = current_count();
        (state.revision)();
        let fetch = !first.replace(false) || count != reply_count;
        let id = fetch_id.clone();
        async move {
            if fetch {
                Some((verified_revision, api::note_replies(id, None).await))
            } else {
                None
            }
        }
    });

    let page = match refreshed.read().as_ref().and_then(Option::as_ref) {
        Some((revision, Ok(page))) if *revision == verified_revision => page.clone(),
        Some((revision, Err(err))) if *revision == verified_revision => {
            return rsx! { ErrorNotice { message: err.to_string() } };
        }
        _ => initial,
    };
    rsx! { PublicNotes { initial: page, source: PublicSource::Replies(note_id), verified_revision } }
}

#[component]
pub fn ProfilePage(username: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page",
            Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} "타임라인으로" }
            for username in [username] {
                SuspenseBoundary { key: "{viewer}-{username}", fallback: |_| rsx! { Loading {} },
                    ProfileDetail { username }
                }
            }
        }
    }
}

// Server futures suspend again on restart. Keep the resolved profile handle so its
// header stays mounted while the server checks which posts the viewer may read.
#[component]
fn ProfileDetail(username: String) -> Element {
    let state = use_context::<AppState>();
    let fetch_name = username.clone();
    let mut relation_revision = use_signal(|| 0_u64);
    let previous = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None)));
    let fresh = use_server_future(move || {
        let scope = ((state.incoming)(), relation_revision());
        (state.follow_requests_incoming)();
        let name = fetch_name.clone();
        async move { (scope, api::profile(name, None).await) }
    });
    let resource = match (fresh, previous.get()) {
        (Ok(value), _) => {
            previous.set(Some(value));
            value
        }
        (Err(RenderError::Suspended(_)), Some(value)) => value,
        (Err(error), _) => return Err(error),
    };
    let Some((scope, result)) = resource() else {
        return rsx! { Loading {} };
    };
    let checking_access = scope != ((state.incoming)(), relation_revision());
    match result {
        Err(err) => {
            commit_api_error(&err);
            rsx! {
                document::Title { "프로필을 볼 수 없어요 · NyatiLake" }
                document::Meta { name: "robots", content: "noindex" }
                ProfileLookupError { username, error: err, on_resolved: move |_| relation_revision += 1 }
            }
        }
        Ok(profile) => rsx! {
            document::Title { "{profile.user.display_name} (@{profile.user.handle()}) · NyatiLake" }
            document::Meta { name: "description", content: profile.user.bio.clone() }
            document::Meta { property: "og:title", content: format!("{} (@{}) · NyatiLake", profile.user.display_name, profile.user.handle()) }
            document::Meta { property: "og:description", content: profile.user.bio.clone() }
            ProfileHeader { user: profile.user, relationship: profile.relationship.clone(), mention_icons: profile.mention_icons, on_change: move |_| relation_revision += 1 }
            h2 { class: "detail-section-heading", "작성한 글" }
            if checking_access {
                Loading {}
            } else if profile.relationship.as_ref().is_some_and(|rel| rel.blocked) {
                EmptyState { title: "차단한 계정이에요", description: "이 계정의 글은 숨겨집니다." }
            } else {
                PublicNotes { key: "{profile.relationship:?}", initial: profile.notes, source: PublicSource::Profile(username) }
            }
        },
    }
}

#[derive(Clone, PartialEq)]
enum PublicSource {
    Profile(String),
    Replies(String),
}

#[component]
fn PublicNotes(
    initial: FeedPage,
    source: PublicSource,
    #[props(default)] verified_revision: u64,
) -> Element {
    // Public detail pages keep one bounded page and expose explicit pagination.
    let mut older = use_signal(|| None::<(u64, FeedPage)>);

    let page = match older() {
        Some((revision, page)) if revision == verified_revision => page,
        _ => initial,
    };

    let replies = matches!(&source, PublicSource::Replies(_));
    let next = page.next_cursor.clone();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let fetch_source = source.clone();

    let more = move |_| {
        if busy() {
            return;
        }
        let Some(cursor) = next.clone() else {
            return;
        };
        let source = fetch_source.clone();
        busy.set(true);
        error.set(None);

        spawn(async move {
            let result = match source {
                PublicSource::Profile(username) => api::profile(username, Some(cursor))
                    .await
                    .map(|profile| profile.notes),
                PublicSource::Replies(id) => api::note_replies(id, Some(cursor)).await,
            };
            match result {
                Ok(result) => older.set(Some((verified_revision, result))),
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    };
    rsx! {
        div { class: "public-notes",
            if page.items.is_empty() {
                if replies { p { class: "thread-empty", "아직 답글이 없어요." } }
                else { p { class: "thread-empty", "표시할 글이 없어요." } }
            }
            for note in page.items { PublicNoteCard { key: "{note.id}", note } }
            if let Some(message) = error() { ErrorNotice { message } }
            if page.next_cursor.is_some() { button { class: "load-more", disabled: busy(), onclick: more, if busy() { "불러오는 중" } else if replies { "이전 답글" } else { "이전 글" } ArrowDown {} } }
        }
    }
}

#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    #[cfg(feature = "server")]
    dioxus::fullstack::FullstackContext::commit_http_status(
        dioxus::fullstack::StatusCode::NOT_FOUND,
        None,
    );
    rsx! {
        document::Title { "페이지를 찾을 수 없어요 · NyatiLake" }
        document::Meta { name: "robots", content: "noindex" }
        main { class: "not-found",
            h1 { "페이지를 찾을 수 없어요" }
            p { "입력한 주소를 확인해 주세요." }
            Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
        }
    }
}

pub(super) fn commit_api_error(error: &ServerFnError) {
    #[cfg(feature = "server")]
    dioxus::fullstack::FullstackContext::commit_error_status(error.clone());
    #[cfg(not(feature = "server"))]
    let _ = error;
}
