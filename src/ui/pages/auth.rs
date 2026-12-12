use super::*;

pub(in crate::ui) mod email;
use crate::contracts::auth::{
    EmailProof, EMAIL_ADDRESS_MAX_BYTES, SIGNUP_CAPTCHA_ERROR, SIGNUP_EMAIL_ERROR,
};
pub use email::PasswordRecovery;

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
        let result = api::membership::check_signup_invitation(token.clone()).await;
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

    let state = use_context::<AppState>();
    let signed_in = (state.account)().is_some();
    let nav = navigator();
    let error = use_signal(|| None::<String>);
    let on_account = use_callback(move |account: crate::models::account::Account| {
        signup_captcha::forget_quiz_pass();
        if let Some(Ok(site)) = info.write().as_mut() {
            site.initial_setup = false;
        }
        let account_id = account.id.clone();
        state.set_account(Some(account));
        let viewer_revision = *state.viewer_revision.peek();
        let settings_epochs = state.settings_epochs();
        spawn(async move {
            if let Ok(settings) = api::settings::settings().await {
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
        });
    });
    let invitation = use_signup_invitation(joining);

    let invitation = invitation.read();
    let token = invitation
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned()
        .flatten();
    let bootstrap = joining && initial_setup && token.is_none();
    let checking_captcha = joining && !bootstrap;
    let action = if bootstrap {
        Message::InitialSetup
    } else if joining {
        Message::Signup
    } else {
        Message::Login
    };
    let heading = action.text();

    if joining && signed_in {
        return rsx! {
            main { class: "login-main signup-main", section { class: "login-card",
                h1 { "{site_name}" }
                Link { to: Route::Timeline {}, class: "button button-primary", {Message::OpenApp.text()} }
            } }
        };
    }
    if joining && (loading_site || ((state.interactive)() && invitation.is_none())) {
        return rsx! { main { class: "login-main signup-main", section { class: "login-card", aria_busy: true, h1 { "{heading}" } } } };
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
            main { class: "login-main signup-main", section { class: "login-card",
                h1 { "{heading}" }
                p { {message.text()} }
                Link { to: Route::Login {}, class: "public-home-link", {Message::Login.text()} }
            } }
        };
    }
    let has_rules = joining && !initial_setup && site.has_rules;
    if checking_captcha {
        return rsx! {
            main { class: "login-main signup-main",
                signup_captcha::SignupChallenge { token, has_rules, on_account }
            }
        };
    }
    let signup_link = (!joining && !signed_in && (initial_setup || site.registration_open))
        .then_some(if initial_setup {
            Message::InitialSetup
        } else {
            Message::Signup
        });
    rsx! {
        main { class: if joining { "login-main signup-main" } else { "login-main" },
            AccountCredentials { action, error, signup_link, on_account, children: rsx! {} }
        }
    }
}

#[component]
pub(super) fn SignupRulesLink() -> Element {
    rsx! {
        Link { class: "public-home-link", to: Route::Rules {}, new_tab: true,
            rel: "noopener noreferrer", {Message::SignupRulesLink.text()} }
    }
}

#[component]
pub(super) fn AccountCredentials(
    action: Message,
    mut error: Signal<Option<String>>,
    on_account: EventHandler<crate::models::account::Account>,
    token: Option<String>,
    signup_link: Option<Message>,
    captcha_pass: Option<signup_captcha::CaptchaPass>,
    #[props(default)] has_rules: bool,
    #[props(default)] quiz_verified: bool,
    #[props(default)] on_failure: EventHandler<ServerFnError>,
    children: Element,
) -> Element {
    let joining = action != Message::Login;
    let bootstrap = action == Message::InitialSetup;
    let heading = action.text();
    let mut info = use_site_info();
    let mut needs_code = use_signal(|| false);
    let mut username_field = use_signal(|| None::<Rc<MountedData>>);
    let mut otp_field = use_signal(|| None::<Rc<MountedData>>);
    let mut busy = use_signal(|| false);
    let challenge = needs_code();
    let submitting = busy();
    let captcha_ready = captcha_pass.is_none_or(|pass| pass.read().is_some());
    let mut capabilities = use_server_future(api::auth::email_capabilities)?;
    let email_capability = capabilities.read();
    let available = email_capability
        .as_ref()
        .and_then(|result| result.as_ref().ok());
    let email_required =
        joining && !bootstrap && available.is_some_and(|config| config.signup_required);
    let recovery_available = !joining && available.is_some_and(|config| config.enabled);
    let email_unknown = joining && !bootstrap && available.is_none();
    let mut mail_username = use_signal(String::new);
    let mut email_address = use_signal(String::new);
    let mut email_challenge = use_signal(|| None::<String>);
    let mut emailing = use_signal(|| false);
    let waiting_for_mail = emailing();
    let has_email_code = email_challenge.read().is_some();
    let used_external_captcha =
        email_required && has_email_code && captcha_pass.is_some() && !quiz_verified;
    let captcha_blocked = !(captcha_ready || used_external_captcha);
    let invitation_for_email = token.clone();
    let submit_label = if challenge {
        Message::LoginOtpSubmit.text()
    } else {
        heading.clone()
    };

    rsx! {
        form { class: "login-card login-account-form", method: "post",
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
                if busy() || emailing() || email_unknown {
                    return;
                }
                let email_proof = if email_required {
                    let Some(challenge) = email_challenge() else { return; };
                    Some(EmailProof { challenge, code: email::form_value(&event, "email-code") })
                } else {
                    None
                };
                let captcha = if used_external_captcha {
                    None
                } else if let Some(pass) = captcha_pass {
                    let Some(proof) = pass() else { return; };
                    Some(proof)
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
                        api::auth::signup_with_invitation(name, pass, token, captcha, email_proof).await
                    } else if joining {
                        api::auth::signup(name, pass, captcha, email_proof).await
                    } else {
                        api::auth::login(name, pass, otp).await
                    };
                    match result {
                        Ok(account) => {
                            on_account.call(account);
                            return;
                        }
                        Err(ServerFnError::ServerError { code: crate::contracts::auth::LOGIN_OTP_REQUIRED, .. })
                            if !joining && !challenge =>
                        {
                            needs_code.set(true);
                        }
                        Err(err) => {
                            let message = match &err {
                                ServerFnError::ServerError { message, .. } if joining => message.clone(),
                                _ if joining => Message::SignupFailed.text(),
                                _ => login_error(&err, challenge),
                            };
                            error.set(Some(message));

                            if let Some(field) = otp_field() {
                                focus_account_field(field);
                            }
                            if joining && !matches!(&err,
                                ServerFnError::ServerError { details: Some(details), .. }
                                if details.get(SIGNUP_EMAIL_ERROR).and_then(serde_json::Value::as_bool) == Some(true)
                            ) {
                                on_failure.call(err);
                            }
                            if bootstrap {
                                if let Ok(site) = api::site::site_info().await {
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
                } else if quiz_verified {
                    p { class: "signup-step", {Message::SignupCredentialsStep.text()} }
                }
                div { class: "login-field",
                    label { r#for: "username", {Message::LoginUsername.text()} }
                    div { class: "input-prefix", span { aria_hidden: "true", "@" } input {
                        id: "username", name: "username", autocomplete: "username", autofocus: true,
                        readonly: submitting || waiting_for_mail || challenge, required: !challenge,
                        tabindex: challenge.then_some("-1"),
                        oninput: move |event| {
                            if email_required {
                                mail_username.set(event.value());
                                email_challenge.set(None);
                            }
                        },
                        onmounted: move |event| {
                            let field = event.data();
                            if quiz_verified {
                                focus_account_field(field.clone());
                            }
                            username_field.set(Some(field));
                        },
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
                {children}
                if email_required {
                    div { class: "email-signup",
                        p { id: "signup-email-hint", class: "section-description", {Message::SignupEmailHint.text()} }
                        div { class: "login-field",
                            label { r#for: "signup-email", {Message::EmailAddress.text()} }
                            input { id: "signup-email", name: "email", r#type: "email", autocomplete: "email",
                                aria_describedby: "signup-email-hint", maxlength: EMAIL_ADDRESS_MAX_BYTES as i64,
                                required: true, readonly: submitting || waiting_for_mail, value: "{email_address}",
                                oninput: move |event| {
                                    email_address.set(event.value());
                                    email_challenge.set(None);
                                    error.set(None);
                                },
                            }
                        }
                        if has_email_code {
                            p { class: "section-description", role: "status", {Message::EmailCodeSent.text()} }
                            email::EmailCodeField { id: "signup-email-code", busy: submitting || waiting_for_mail }
                        }
                        button { r#type: "button", class: "button button-secondary",
                            disabled: submitting || waiting_for_mail || !captcha_ready || mail_username.read().is_empty() || email_address.read().is_empty(),
                            onclick: move |_| {
                                if emailing() || busy() { return; }
                                let username = mail_username().trim().trim_start_matches('@').to_owned();
                                let address = email_address();
                                let invitation = invitation_for_email.clone();
                                let captcha = captcha_pass.and_then(|pass| pass());
                                emailing.set(true);
                                error.set(None);
                                spawn(async move {
                                    match api::auth::begin_signup_email(username, address, invitation, captcha).await {
                                        Ok(id) => email_challenge.set(Some(id)),
                                        Err(err) => {
                                            error.set(Some(email::email_error(&err)));
                                            let captcha_error = matches!(&err,
                                                ServerFnError::ServerError { details: Some(details), .. }
                                                if details.get(SIGNUP_CAPTCHA_ERROR).and_then(serde_json::Value::as_bool) == Some(true)
                                            );
                                            if captcha_error || (captcha_pass.is_some() && !quiz_verified &&
                                                matches!(&err, ServerFnError::ServerError { code: 429 | 503, .. }))
                                            {
                                                on_failure.call(err);
                                            }
                                        }
                                    }
                                    emailing.set(false);
                                });
                            },
                            {if waiting_for_mail { Message::EmailSending } else if has_email_code { Message::EmailResendCode } else { Message::EmailSendCode }.text()}
                        }
                    }
                }
                if email_unknown {
                    ErrorNotice { message: Message::EmailUnavailable.text() }
                    button { r#type: "button", class: "button button-secondary",
                        onclick: move |_| capabilities.restart(), {Message::AuthenticatorRetry.text()}
                    }
                }
                if let Some(message) = error() { ErrorNotice { message } }
                button { r#type: "submit", class: "button button-primary login-submit",
                    disabled: submitting || waiting_for_mail || captcha_blocked || email_unknown || (email_required && !has_email_code),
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
                } else if let Some(link) = signup_link {
                    Link { to: Route::Signup {}, class: "public-home-link",
                        {link.text()}
                    }
                }
                if recovery_available && !challenge {
                    Link { to: Route::PasswordRecovery {}, class: "public-home-link", {Message::ForgotPassword.text()} }
                }
                if has_rules { SignupRulesLink {} }
        }
    }
}

fn login_error(error: &ServerFnError, challenge: bool) -> String {
    match error {
        ServerFnError::ServerError {
            code: 429, details, ..
        } => {
            let seconds = details
                .as_ref()
                .and_then(|details| details.get("retry_after_seconds"))
                .and_then(serde_json::Value::as_u64)
                .filter(|seconds| (1..=60).contains(seconds));
            match seconds {
                Some(seconds) => crate::ui::i18n::login_retry(seconds as i64),
                None => Message::LoginThrottled.text(),
            }
        }
        ServerFnError::ServerError { code: 401, .. } if challenge => {
            Message::LoginOtpInvalid.text()
        }
        ServerFnError::ServerError { code: 401, .. } => Message::LoginInvalid.text(),
        _ => Message::LoginUnavailable.text(),
    }
}

fn account_form_values(event: &FormEvent) -> (String, String, Option<String>) {
    let mut username = String::new();
    let mut password = String::new();
    let mut code = None;
    for (name, value) in event.values() {
        let dioxus::html::FormValue::Text(value) = value else {
            continue;
        };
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
        if let Some(input) = _field
            .downcast::<Element>()
            .and_then(Element::dyn_ref::<HtmlInputElement>)
        {
            input.set_value("");
        }
    }
}

fn focus_account_field(field: Rc<MountedData>) {
    spawn(async move {
        let _ = field.set_focus(true).await;
    });
}
