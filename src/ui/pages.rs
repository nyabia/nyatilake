use super::{
    composer::publishing::{PublicationOrigin, TransferStatus},
    deck_order::{DeckWorkspace, MobileWorkspace, use_single_column},
    feed::{FeedColumn, NotificationsColumn},
    i18n::Message,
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
use std::rc::Rc;

mod signup_captcha;

#[component]
fn ShareHead(data: ShareMetadata) -> Element {
    rsx! {
        document::Meta { name: "description", content: data.description.clone() }
        document::Meta { property: "og:title", content: data.title }
        document::Meta { property: "og:description", content: data.description }
        document::Meta { property: "og:image", content: data.image }
    }
}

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
                }
                SuspenseBoundary { fallback: |_| rsx! { Loading { label: Message::PublicPreviewLoading.text() } }, PublicPreview {} }
            }
        }
    }
}

#[component]
fn PublicPreview() -> Element {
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
                        for note in page.items.into_iter().take(2) { PublicNoteCard { key: "{note.id}", note } }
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
    let mut captcha_pass: signup_captcha::CaptchaPass = use_signal(|| None);
    let mut captcha_attempt = use_signal(|| 0_u64);

    let state = use_context::<AppState>();
    let signed_in = (state.account)().is_some();
    let nav = navigator();
    let mut needs_code = use_signal(|| false);
    let mut username_field = use_signal(|| None::<Rc<MountedData>>);
    let mut otp_field = use_signal(|| None::<Rc<MountedData>>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let invitation = use_signup_invitation(joining);

    let invitation = invitation.read();
    let token = invitation
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned()
        .flatten();
    let bootstrap = joining && initial_setup && token.is_none();
    let checking_captcha = joining && !bootstrap;
    let action = if bootstrap { Message::InitialSetup } else if joining { Message::Signup } else { Message::Login };
    let heading = action.text();

    if joining && signed_in {
        return rsx! {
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
            main { class: "login-main", section { class: "login-card",
                h1 { "{heading}" }
                p { {message.text()} }
                Link { to: Route::Login {}, class: "public-home-link", {Message::Login.text()} }
            } }
        };
    }
    let challenge = needs_code();
    let submitting = busy();
    let captcha_blocked = checking_captcha && captcha_pass.read().is_none();
    let submit_label = if challenge { Message::LoginOtpSubmit.text() } else { heading.clone() };

    rsx! {
        main { class: "login-main",
            form { class: "login-card", method: "post",
            onreset: move |event| {
                if busy() {
                    event.prevent_default();
                    return;
                }
                needs_code.set(false);
                otp_field.set(None);
                error.set(None);
                if let Some(field) = username_field() {
                    focus_account_field(field);
                }
            },
            onsubmit: move |event| {
                event.prevent_default();
                let token = token.clone();
                if busy() {
                    return;
                }
                let captcha = if checking_captcha {
                    let Some(proof) = captcha_pass() else { return; };
                    proof
                } else {
                    None
                };
                busy.set(true);
                error.set(None);

                let (name, pass, otp) = account_form_values(&event);
                if let Some(field) = otp_field() {
                    clear_account_code(&field);
                }
                spawn(async move {
                    let result = if let Some(token) = token {
                        api::signup_with_invitation(name, pass, token, captcha).await
                    } else if joining {
                        api::signup(name, pass, captcha).await
                    } else {
                        api::login(name, pass, otp).await
                    };
                    match result {
                        Ok(account) => {
                            if let Some(Ok(site)) = info.write().as_mut() {
                                site.initial_setup = false;
                            }
                            let account_id = account.id.clone();
                            state.set_account(Some(account));
                            let viewer_revision = *state.viewer_revision.peek();
                            let settings_epochs = state.settings_epochs();
                            if let Ok(settings) = api::settings().await {
                                if settings.account.id == account_id
                                    && viewer_revision == *state.viewer_revision.peek()
                                {
                                    state.apply_settings(settings, settings_epochs);
                                }
                            }
                            if joining {
                                nav.replace(Route::Timeline {});
                            } else {
                                nav.push(Route::Timeline {});
                            }
                        }
                        Err(ServerFnError::ServerError { code: api::LOGIN_OTP_REQUIRED, .. })
                            if !joining && !challenge =>
                        {
                            needs_code.set(true);
                        }
                        Err(err) => {
                            let message = if joining { err.to_string() } else { login_error(&err, challenge) };
                            error.set(Some(message));

                            if let Some(field) = otp_field() {
                                focus_account_field(field);
                            }
                            if checking_captcha {
                                captcha_pass.set(None);
                                captcha_attempt += 1;
                            }
                            if bootstrap {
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
                if bootstrap {
                    p { class: "section-description", {Message::InitialSetupHint.text()} }
                }
                div { class: "login-field",
                    label { r#for: "username", {Message::LoginUsername.text()} }
                    div { class: "input-prefix", span { aria_hidden: "true", "@" } input {
                        id: "username", name: "username", autocomplete: "username", autofocus: true,
                        readonly: submitting || challenge, required: !challenge,
                        tabindex: challenge.then_some("-1"),
                        onmounted: move |event| username_field.set(Some(event.data())),
                    } }
                }
                div { class: (!challenge).then_some("login-field"), hidden: challenge,
                    label { r#for: "password", {Message::LoginPassword.text()} }
                    input {
                        id: "password", name: "password", r#type: "password",
                        autocomplete: if joining { "new-password" } else { "current-password" },
                        readonly: submitting || challenge, required: !challenge,
                        aria_describedby: joining.then_some("signup-password-hint"),
                    }
                }
                if joining {
                    p { id: "signup-password-hint", class: "section-description", {Message::SignupPasswordHint.text()} }
                } else if challenge {
                    div { class: "login-field login-otp",
                        label { r#for: "otp", {Message::LoginOtpLabel.text()} }
                        input {
                            id: "otp", name: "code", inputmode: "numeric", autocomplete: "one-time-code",
                            maxlength: 6, pattern: OTP_INPUT_PATTERN, required: true, readonly: submitting,
                            aria_describedby: "login-otp-hint",
                            onmounted: move |event| {
                                let field = event.data();
                                focus_account_field(field.clone());
                                otp_field.set(Some(field));
                            },
                        }
                        p { id: "login-otp-hint", class: "section-description", {Message::LoginOtpHint.text()} }
                    }
                }
                if checking_captcha {
                    signup_captcha::SignupChallenge { key: "{captcha_attempt}", pass: captcha_pass }
                }
                if let Some(message) = error() { ErrorNotice { message } }
                button { r#type: "submit", class: "button button-primary login-submit", disabled: submitting || captcha_blocked,
                    if submitting {
                        LoaderCircle { class: "loading-icon" }
                        {if joining { Message::SignupBusy } else { Message::LoginSubmitting }.text()}
                    } else {
                        "{submit_label}" ArrowRight {}
                    }
                }
                if challenge {
                    button { r#type: "reset", class: "button button-secondary", disabled: submitting,
                        {Message::LoginOtpBack.text()}
                    }
                } else if !joining && !signed_in && (initial_setup || site.registration_open) {
                    Link { to: Route::Signup {}, class: "public-home-link",
                        {if initial_setup { Message::InitialSetup } else { Message::Signup }.text()}
                    }
                }
                if joining && !initial_setup && site.has_rules {
                    Link { class: "public-home-link", to: Route::Rules {}, new_tab: true,
                        rel: "noopener noreferrer", {Message::SignupRulesLink.text()} }
                }
            }
        }
    }
}

fn login_error(error: &ServerFnError, challenge: bool) -> String {
    match error {
        ServerFnError::ServerError { code: 429, details, .. } => {
            let seconds = details.as_ref()
                .and_then(|details| details.get("retry_after_seconds"))
                .and_then(serde_json::Value::as_u64)
                .filter(|seconds| (1..=60).contains(seconds));
            match seconds {
                Some(seconds) => super::i18n::login_retry(seconds as i64),
                None => Message::LoginThrottled.text(),
            }
        }
        ServerFnError::ServerError { code: 401, .. } if challenge => Message::LoginOtpInvalid.text(),
        ServerFnError::ServerError { code: 401, .. } => Message::LoginInvalid.text(),
        _ => Message::LoginUnavailable.text(),
    }
}

fn account_form_values(event: &FormEvent) -> (String, String, Option<String>) {
    let mut username = String::new();
    let mut password = String::new();
    let mut code = None;
    for (name, value) in event.values() {
        let dioxus::html::FormValue::Text(value) = value else { continue; };
        match name.as_str() {
            "username" => username = value.trim().trim_start_matches('@').to_owned(),
            "password" => password = value,
            "code" => code = Some(value),
            _ => {}
        }
    }
    (username, password, code)
}

fn clear_account_code(_field: &MountedData) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use web_sys::{wasm_bindgen::JsCast, Element, HtmlInputElement};
        if let Some(input) = _field.downcast::<Element>().and_then(Element::dyn_ref::<HtmlInputElement>) {
            input.set_value("");
        }
    }
}

fn focus_account_field(field: Rc<MountedData>) {
    spawn(async move {
        let _ = field.set_focus(true).await;
    });
}

fn use_timeline_shortcuts() {
    let mut listener = use_signal(|| None::<document::Eval>);
    use_effect(move || {
        listener.set(Some(document::eval(
            r#"
            const scopeSelector = '[data-timeline-shortcuts]';
            const slotSelector = '.feed-slot:not([hidden])';
            const cardSelector = '.feed-page > article[data-timeline-entry]';
            const permalink = 'a[data-note-shortcut="open"][href]';
            const editor = 'input, textarea, select, [role="textbox"], [role="searchbox"], [role="combobox"], [role="spinbutton"]';
            const actions = new Map([['Enter', 'open'], ['r', 'reply'], ['e', 'reaction'], ['b', 'renote'], ['m', 'more']]);
            const visible = element => element?.getClientRects().length
                && !element.closest('[hidden], [inert], [aria-hidden="true"]')
                && getComputedStyle(element).visibility === 'visible';
            const enabled = element => visible(element) && !element.matches(':disabled, [aria-disabled="true"]');
            const slotFor = (columns, key) => Array.from(columns.querySelectorAll(slotSelector))
                .find(slot => slot.dataset.shortcutKey === key);
            const feedScroll = slot => slot?.querySelector('.feed-slot-list:not([hidden]) .feed-scroll');

            let returnTo, restoration;
            const remember = (columns, slot, card, viaLink) => {
                returnTo = { columns, key: slot.dataset.shortcutKey, entry: card.dataset.timelineEntry, viaLink, url: location.href };
            };
            const popstate = () => {
                restoration?.disconnect();
                if (returnTo?.url !== location.href) return;
                const { columns, key, entry, viaLink, url } = returnTo;
                returnTo = undefined;
                if (!columns.isConnected) return;

                const restore = () => {
                    if (location.href !== url || !columns.isConnected) return restoration.disconnect();
                    if (!columns.matches(scopeSelector) || !visible(columns)) return;
                    restoration.disconnect();
                    if (document.activeElement !== document.body && visible(document.activeElement)) return;
                    const scroll = feedScroll(slotFor(columns, key));
                    const original = scroll?.querySelector(`${cardSelector}[data-timeline-entry="${CSS.escape(entry)}"]`);
                    const target = viaLink ? original?.querySelector(permalink) ?? original : original;
                    if (visible(target)) target.focus({ preventScroll: true });
                };
                restoration = new MutationObserver(restore);
                restoration.observe(columns, { subtree: true, childList: true, attributeFilter: ['data-timeline-shortcuts', 'hidden'] });
                restore();
            };

            const keydown = event => {
                const { key } = event;
                const action = actions.get(key);
                const arrow = key === 'ArrowDown' || key === 'ArrowUp';
                if (!action && !arrow && key !== 'j' && key !== 'k' && key !== 'n') return;
                if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey
                    || event.shiftKey || event.isComposing || event.keyCode === 229) return;
                const target = event.target instanceof Element ? event.target : document.activeElement;
                if (target?.isContentEditable || target?.closest(editor)) return;

                const columns = target?.closest(scopeSelector)
                    ?? Array.from(document.querySelectorAll(scopeSelector)).find(visible);
                if (!visible(columns) || document.querySelector('dialog[open], :popover-open:not(.column-info-popover)')
                    || Array.from(document.querySelectorAll('[role="dialog"], [role="alertdialog"], [aria-modal="true"]')).some(visible)) return;

                if (key === 'n') {
                    if (event.repeat) return;
                    for (const launcher of document.querySelectorAll('button.compose-launch:enabled')) {
                        if (!visible(launcher)) continue;
                        event.preventDefault();
                        launcher.click();
                        break;
                    }
                    return;
                }

                const cell = target?.closest(slotSelector);
                const slot = columns.contains(cell) ? cell : slotFor(columns, columns.dataset.shortcutKey);
                const scroll = feedScroll(slot);
                if (!visible(scroll)) return;
                const bounds = scroll.getBoundingClientRect();
                const viewport = columns.getBoundingClientRect();
                if (bounds.right <= viewport.left || bounds.left >= viewport.right
                    || bounds.bottom <= viewport.top || bounds.top >= viewport.bottom) return;
                const candidate = target?.closest(cardSelector);
                const card = scroll.contains(candidate) && visible(candidate) ? candidate : null;
                const articleFocused = target === card && document.activeElement === card;
                if (action) {
                    if (!card || event.repeat) return;
                    if (!articleFocused) {
                        // Remember native keyboard activation without replacing its link behavior.
                        if (action === 'open' && target.matches(permalink)) remember(columns, slot, card, true);
                        return;
                    }
                    const control = card.querySelector(action === 'open' ? permalink : `button[data-note-shortcut="${action}"]`);
                    if (!enabled(control) || control.closest('article.note-card') !== card) return;
                    if (action === 'open') remember(columns, slot, card, false);
                    else control.focus({ preventScroll: true }); // Native popovers restore to the invoker.
                    event.preventDefault();
                    control.click();
                    return;
                }
                if (arrow && !articleFocused) return;

                const top = bounds.top + scroll.clientTop;
                const bottom = top + scroll.clientHeight;
                const cards = scroll.querySelectorAll(cardSelector);
                const current = Array.prototype.indexOf.call(cards, card);
                const direction = key === 'j' || key === 'ArrowDown' ? 1 : -1;
                const start = current < 0 ? (direction > 0 ? -1 : cards.length) : current;
                for (let index = start + direction; index >= 0 && index < cards.length; index += direction) {
                    const next = cards[index];
                    if (!visible(next)) continue;
                    const rect = next.getBoundingClientRect();
                    if (current < 0 && (rect.bottom <= top || rect.top >= bottom)) continue;
                    event.preventDefault();
                    next.focus({ preventScroll: true });
                    if (rect.top < top || rect.bottom > bottom) {
                        const offset = rect.top < top || rect.height > scroll.clientHeight
                            ? rect.top - top : rect.bottom - bottom;
                        scroll.scrollBy({ top: offset, behavior: 'instant' });
                    }
                    return;
                }
                if (current >= 0 && direction > 0 && !event.repeat) {
                    const more = scroll.querySelector(':scope > button[data-timeline-load-more]');
                    if (enabled(more)) {
                        event.preventDefault();
                        more.click();
                    }
                }
            };
            document.addEventListener('keydown', keydown);
            window.addEventListener('popstate', popstate);
            try { await dioxus.recv(); }
            finally {
                restoration?.disconnect();
                document.removeEventListener('keydown', keydown);
                window.removeEventListener('popstate', popstate);
            }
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
    let narrow = (use_context::<MobileColumns>().narrow)();
    let desktop = narrow == Some(false);
    let viewer = (state.viewer_revision)();
    use_timeline_shortcuts();

    rsx! {
        if deck {
            DeckWorkspace { key: "{viewer}",
                note_id: if notifications { None } else { note_id.clone() },
                placement: placement.clone(), shown: shown && !notifications,
            }
        }
        if narrow == Some(true) {
            MobileWorkspace { key: "{viewer}", note_id: note_id.clone(), placement: placement.clone(), shown, notifications }
        } else if narrow.is_none() && shown {
            Loading {}
        }
        if !deck {
            SingleTimeline { key: "{viewer}", note_id, placement, desktop, shown: shown && !notifications }
        }
        if notifications && desktop {
            div { class: "workspace notifications-mode",
                div { class: "feed-columns",
                    div { class: "feed-slot",
                        TimelineFeed { key: "{viewer}", column: Column::Notifications, active: true, shown, standalone: true }
                    }
                }
            }
        }
    }
}

#[component]
fn SingleTimeline(
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    desktop: bool,
    shown: bool,
) -> Element {
    let interactive = (use_context::<AppState>().interactive)();
    let mut selected = use_single_column();
    let route = use_route::<Route>();
    let detail = note_id.is_some();
    let target = placement.as_ref().map_or(Column::Home, |place| place.column);
    let active = if detail { target } else { selected() };
    let origin = if detail && placement.as_ref().and_then(NotePlacement::timeline_column).is_none() {
        PublicationOrigin::Page(route)
    } else {
        PublicationOrigin::Feed(active)
    };
    let shortcuts = shown && !detail && interactive;
    if !desktop { return VNode::empty(); }

    rsx! {
        div { class: "workspace single-mode", hidden: !shown,
            if !detail {
                nav { class: "feed-tabs", aria_label: "타임라인 선택",
                    for column in Column::ALL {
                        button { key: "{column.key()}", r#type: "button", aria_label: column.label(), title: column.label(),
                            class: if active == column { "selected" } else { "" }, aria_pressed: active == column,
                            onclick: move |_| selected.set(column),
                            ColumnIcon { column } "{column.label()}"
                        }
                    }
                    if shown {
                        ColumnInfo { key: "{active.key()}", label: active.label(), kind: ColumnInfoKind::Feed(active) }
                    }
                }
            }
            div { class: "feed-columns", "data-timeline-shortcuts": shortcuts.then_some(""),
                "data-shortcut-key": active.key(),
                for column in Column::ALL {
                    div { key: "{column.key()}", class: "feed-slot", "data-shortcut-key": column.key(), hidden: active != column,
                        TimelineFeed { column, active: shown && active == column, shown: shown && !detail && active == column }
                        if active == column {
                            if let Some(id) = &note_id {
                                TimelineNote { id: id.clone(), column, placement: placement.clone(), origin: origin.clone() }
                            }
                        }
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
        Column::Local => rsx! { super::site_icon::LocalSiteIcon { class: "local-column-icon", fallback: rsx! { Server {} } } },
        Column::Social => rsx! { Users {} },
        Column::Global => rsx! { Globe {} },
        Column::Notifications => rsx! { Bell {} },
    }
}

#[component]
pub(super) fn TimelineFeed(
    column: Column,
    active: bool,
    shown: bool,
    deck_cell: Option<String>,
    #[props(default)] standalone: bool,
) -> Element {
    use_context_provider(|| deck_cell.as_deref()
        .map_or(PublicationOrigin::Feed(column), |id| PublicationOrigin::DeckCell(id.into())));
    use_context_provider(|| NotePlacement { column, deck_cell, from: Workspace::Timeline });
    rsx! {
        div { class: "feed-slot-list", hidden: !shown,
            match column {
                Column::Home => rsx! { FeedColumn { active, shown, kind: FeedKind::Home } },
                Column::Local => rsx! { FeedColumn { active, shown, kind: FeedKind::Local } },
                Column::Social => rsx! { FeedColumn { active, shown, kind: FeedKind::Social } },
                Column::Global => rsx! { FeedColumn { active, shown, kind: FeedKind::Global } },
                Column::Notifications => rsx! { NotificationsColumn { active, shown, standalone } },
            }
        }
    }
}

#[component]
pub(super) fn TimelineNote(id: String, column: Column, placement: Option<NotePlacement>, origin: PublicationOrigin) -> Element {
    let nav = navigator();
    let can_pop = placement.is_some();
    rsx! {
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
                for placement in [placement] {
                    div { key: "{id}-{placement:?}", class: "feed-scroll app-note-scroll",
                        TransferStatus { origin: origin.clone() }
                        SuspenseBoundary { fallback: |_| rsx! { Loading {} },
                            AppNoteDetail { id: note_db_id(&id), placement: placement.unwrap_or_default(), origin: origin.clone() }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AppNoteDetail(id: String, placement: NotePlacement, origin: PublicationOrigin) -> Element {
    use_context_provider(|| placement);
    use_context_provider(|| origin);
    rsx! { NoteDetail { id } }
}

#[component]
pub fn NotePage(id: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page",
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
    let standalone = try_use_context::<NotePlacement>().is_none();

    match result {
        Err(error) => {
            commit_api_error(&error);
            if matches!(error, ServerFnError::ServerError { code: 404, .. }) {
                rsx! { NoteUnavailable {} }
            } else {
                let title = Message::NoteDetailLoadError.text();
                rsx! {
                    document::Meta { name: "robots", content: "noindex" }
                    ErrorNotice { message: title }
                }
            }
        }
        Ok(thread) if state.deleted_notes.read().contains(&thread.note.id) => rsx! { NoteUnavailable {} },
        Ok(thread) => {
            let displayed = if thread.note.pure_renote {
                available_renote_target(&thread.note, state)
            } else {
                Some(&thread.note)
            };
            let indexed = thread.share.is_some() && displayed.is_some();
            let conversation = displayed.map(|note| (note.id.clone(), note.reply_count));
            rsx! {
                if standalone && indexed {
                    if let Some(data) = thread.share { ShareHead { data } }
                }
                if !indexed { document::Meta { name: "robots", content: "noindex" } }
                if standalone {
                    PublicBackLink {}
                }
                div { class: "thread-content",
                    if let (Some(parent), Some(_)) = (thread.parent, &conversation) {
                        div { class: "thread-parent",
                            p { class: "thread-parent-label", Reply {} "답글을 남긴 글" }
                            PublicNoteCard { note: parent }
                        }
                    }
                    div { class: "thread-note", aria_current: "location", PublicNoteCard { note: thread.note, expanded: true } }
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
fn NoteUnavailable() -> Element {
    let signed_in = (use_context::<AppState>().account)().is_some();
    let title = Message::NoteDetailUnavailable.text();
    rsx! {
        document::Meta { name: "robots", content: "noindex" }
        section { aria_label: title.clone(),
            h2 { "{title}" }
            p { {Message::NoteDetailUnavailableHint.text()} }
            if signed_in {
                Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} {Message::NoteDetailTimeline.text()} }
            } else {
                p { {Message::NoteDetailLoginHint.text()} }
                Link { to: Route::Login {}, class: "button button-primary", {Message::Login.text()} }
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
fn PublicBackLink() -> Element {
    let state = use_context::<AppState>();
    let (to, label) = if state.account.read().is_some() {
        (Route::Timeline {}, Message::NoteDetailTimeline)
    } else {
        (Route::Landing {}, Message::ServerHomeLink)
    };
    rsx! { Link { to, class: "back-link", ArrowLeft {} {label.text()} } }
}

#[component]
pub fn ProfilePage(username: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page profile-page",
            PublicBackLink {}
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
        let scope = ((state.incoming)(), relation_revision(), (state.profile_pins_revision)());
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
    let pin_revision = (state.profile_pins_revision)();
    let checking_access = scope != ((state.incoming)(), relation_revision(), pin_revision);
    match result {
        Err(err) => {
            commit_api_error(&err);
            rsx! {
                document::Meta { name: "robots", content: "noindex" }
                ProfileLookupError { username, error: err, on_resolved: move |_| relation_revision += 1 }
            }
        }
        Ok(profile) => rsx! {
            if !checking_access {
                if let Some(data) = profile.share { ShareHead { data } }
            }
            ProfileHeader { user: profile.user, relationship: profile.relationship.clone(), mention_icons: profile.mention_icons, profile_fields: profile.profile_fields, on_change: move |_| relation_revision += 1 }
            if checking_access {
                Loading {}
            } else if profile.relationship.as_ref().is_some_and(|rel| rel.blocked) {
                h2 { class: "detail-section-heading", "작성한 글" }
                EmptyState { title: "차단한 계정이에요", description: "이 계정의 글은 숨겨집니다." }
            } else {
                super::profile_pins::PinnedNotes { notes: profile.pinned_notes }
                h2 { class: "detail-section-heading", "작성한 글" }
                {rsx! { PublicNotes { key: "{profile.relationship:?}-{pin_revision}", initial: profile.notes, source: PublicSource::Profile(username) } }}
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
