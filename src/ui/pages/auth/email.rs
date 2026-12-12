use super::{api, focus_account_field, AppState, ErrorNotice, Message, Route};
use crate::{
    contracts::auth::{EmailProof, EMAIL_ADDRESS_MAX_BYTES, EMAIL_CODE_LENGTH, LOGIN_OTP_REQUIRED},
    ui::shared::OTP_INPUT_PATTERN,
};
use dioxus::prelude::*;

const EMAIL_CODE_PATTERN: &str = "[A-Za-z2-7]{12}";

pub(in crate::ui) fn form_value(event: &FormEvent, name: &str) -> String {
    match event.get_first(name) {
        Some(dioxus::html::FormValue::Text(value)) => value,
        _ => String::new(),
    }
}

pub(in crate::ui) fn email_error(err: &ServerFnError) -> String {
    match err {
        ServerFnError::ServerError { message, .. } => message.clone(),
        _ => Message::EmailTryAgain.text(),
    }
}

pub(in crate::ui) fn requires_authenticator(err: &ServerFnError) -> bool {
    matches!(
        err,
        ServerFnError::ServerError {
            code: LOGIN_OTP_REQUIRED,
            ..
        }
    )
}

#[component]
pub(in crate::ui) fn EmailAddressField(id: &'static str, busy: bool, focus: bool) -> Element {
    rsx! {
        div { class: "login-field",
            label { r#for: id, {Message::EmailAddress.text()} }
            input { id, name: "email", r#type: "email", autocomplete: "email", maxlength: EMAIL_ADDRESS_MAX_BYTES as i64,
                required: true, readonly: busy,
                onmounted: move |event| { if focus { focus_account_field(event.data()); } },
            }
        }
    }
}

#[component]
pub(in crate::ui) fn EmailCodeField(id: &'static str, busy: bool) -> Element {
    rsx! {
        div { class: "login-field",
            label { r#for: id, {Message::EmailCode.text()} }
            input { id, name: "email-code", autocomplete: "one-time-code", spellcheck: false,
                autocapitalize: "characters", minlength: EMAIL_CODE_LENGTH as i64,
                maxlength: EMAIL_CODE_LENGTH as i64, pattern: EMAIL_CODE_PATTERN,
                required: true, readonly: busy,
                onmounted: move |event| focus_account_field(event.data()),
            }
        }
    }
}

#[component]
pub(in crate::ui) fn EmailAuthenticatorField(id: &'static str, busy: bool) -> Element {
    rsx! {
        div { class: "login-field",
            label { r#for: id, {Message::LoginOtpLabel.text()} }
            input { id, name: "otp", inputmode: "numeric", autocomplete: "one-time-code",
                maxlength: 6, pattern: OTP_INPUT_PATTERN, required: true, readonly: busy,
            }
            p { class: "section-description", {Message::LoginOtpHint.text()} }
        }
    }
}

#[component]
pub fn PasswordRecovery() -> Element {
    let enabled = use_server_future(api::auth::email_capabilities)?;
    let state = use_context::<AppState>();
    let mut target = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut completed = use_signal(|| false);
    let mut needs_otp = use_signal(|| false);
    let capability = enabled.read();
    let enabled = capability
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .is_some_and(|value| value.enabled);
    let working = busy();

    rsx! {
        main { class: "login-main",
            section { class: "login-card email-recovery", aria_labelledby: "recovery-title",
                h1 { id: "recovery-title", {Message::ResetPassword.text()} }
                if completed() {
                    p { role: "status", {Message::ResetPasswordSaved.text()} }
                } else if enabled {
                    if let Some(challenge) = target() {
                        p { class: "section-description", role: "status", {Message::ForgotPasswordSent.text()} }
                        form { class: "email-form", method: "post",
                            onsubmit: move |event| {
                                event.prevent_default();
                                if busy() { return; }
                                let new_password = form_value(&event, "new-password");
                                if new_password != form_value(&event, "password-confirmation") {
                                    error.set(Some(Message::ChangePasswordMismatch.text()));
                                    return;
                                }
                                let code = needs_otp().then(|| form_value(&event, "otp"));
                                let proof = EmailProof { challenge: challenge.clone(), code: form_value(&event, "email-code") };
                                busy.set(true);
                                error.set(None);
                                let revision = *state.viewer_revision.peek();
                                let had_session = state.account.peek().is_some();
                                spawn(async move {
                                    match api::auth::reset_password(proof, new_password, code).await {
                                        Ok(()) => {
                                            target.set(None);
                                            completed.set(true);
                                            if had_session {
                                                if let Ok(account) = api::auth::current_account().await {
                                                    if revision == *state.viewer_revision.peek() {
                                                        state.set_account(account);
                                                    }
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            if requires_authenticator(&err) {
                                                needs_otp.set(true);
                                            }
                                            error.set(Some(email_error(&err)));
                                        }
                                    }
                                    busy.set(false);
                                });
                            },
                            EmailCodeField { id: "recovery-email-code", busy: working }
                            if needs_otp() { EmailAuthenticatorField { id: "recovery-otp", busy: working } }
                            div { class: "login-field",
                                label { r#for: "recovery-password", {Message::ChangePasswordNew.text()} }
                                input { id: "recovery-password", name: "new-password", r#type: "password", autocomplete: "new-password",
                                    required: true, minlength: 12, readonly: working, aria_describedby: "recovery-password-hint" }
                                p { id: "recovery-password-hint", class: "section-description", {Message::SignupPasswordHint.text()} }
                            }
                            div { class: "login-field",
                                label { r#for: "recovery-confirmation", {Message::ChangePasswordConfirmation.text()} }
                                input { id: "recovery-confirmation", name: "password-confirmation", r#type: "password",
                                    autocomplete: "new-password", required: true, minlength: 12, readonly: working }
                            }
                            if let Some(message) = error() { ErrorNotice { message } }
                            button { r#type: "submit", class: "button button-primary", disabled: working,
                                {if working { Message::ResetPasswordBusy } else { Message::ResetPassword }.text()}
                            }
                        }
                        div { class: "email-actions",
                            button { r#type: "button", class: "button button-secondary", disabled: working,
                                onclick: move |_| { target.set(None); error.set(None); needs_otp.set(false); },
                                {Message::EmailChangeAddress.text()}
                            }
                        }
                    } else {
                        p { class: "section-description", {Message::ForgotPasswordHint.text()} }
                        form { class: "email-form", method: "post",
                            onsubmit: move |event| {
                                event.prevent_default();
                                request_code(form_value(&event, "email"), target, busy, error, needs_otp);
                            },
                            EmailAddressField { id: "recovery-email", busy: working, focus: true }
                            if let Some(message) = error() { ErrorNotice { message } }
                            button { r#type: "submit", class: "button button-primary", disabled: working,
                                {if working { Message::EmailSending } else { Message::EmailSendCode }.text()}
                            }
                        }
                    }
                } else if capability.is_some() {
                    p { {Message::EmailUnavailable.text()} }
                }
                Link { to: Route::Login {}, class: "public-home-link", {Message::ResetPasswordBack.text()} }
            }
        }
    }
}

fn request_code(
    address: String,
    mut target: Signal<Option<String>>,
    mut busy: Signal<bool>,
    mut error: Signal<Option<String>>,
    mut needs_otp: Signal<bool>,
) {
    if busy() {
        return;
    }
    busy.set(true);
    error.set(None);
    spawn(async move {
        match api::auth::forgot_password(address).await {
            Ok(challenge) => {
                target.set(Some(challenge));
                needs_otp.set(false);
            }
            Err(err) => error.set(Some(email_error(&err))),
        }
        busy.set(false);
    });
}
