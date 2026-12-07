use super::{api, ErrorNotice, Loading, Message};
use crate::ui::shared::OTP_INPUT_PATTERN;
use dioxus::prelude::*;

#[component]
pub(super) fn AuthenticatorSettings() -> Element {
    let mut status = use_resource(api::auth::authenticator_enabled);
    let mut editing = use_signal(|| false);
    let mut restore_focus = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let enabled = match status() {
        Some(Ok(enabled)) => enabled,
        Some(Err(_)) => {
            return rsx! {
                ErrorNotice { message: Message::AuthenticatorUnavailable.text() }
                button { id: "authenticator-retry", class: "button", r#type: "button", onclick: move |_| status.restart(),
                    {Message::AuthenticatorRetry.text()}
                }
            }
        }
        None => return rsx! { Loading {} },
    };

    rsx! {
        section { class: "authenticator-settings", aria_labelledby: "authenticator-title",
            div { class: "authenticator-status",
                h4 { id: "authenticator-title", {Message::AccountLoginOtp.text()} }
                span { id: "authenticator-state", aria_live: "polite", {if enabled { Message::AuthenticatorOn } else { Message::AuthenticatorOff }.text()} }
            }
            p { class: "section-description", {Message::AccountLoginOtpHint.text()} }
            if editing() {
                Draft { enabled, close: move |outcome| {
                    editing.set(false);
                    saved.set(matches!(outcome, Outcome::Applied));
                    match outcome {
                        Outcome::Cancelled => status.restart(),
                        Outcome::Applied | Outcome::Refreshed => *status.write() = Some(Ok(!enabled)),
                    }
                } }
            } else {
                button { id: "authenticator-manage", class: "button button-secondary", r#type: "button",
                    onmounted: move |event| { if *restore_focus.peek() { focus_field(event); } },
                    onclick: move |_| {
                        saved.set(false);
                        restore_focus.set(true);
                        editing.set(true);
                    },
                    {if enabled { Message::AuthenticatorDisable } else { Message::AuthenticatorEnroll }.text()}
                }
            }
            div { class: "save-success", role: "status",
                if saved() { {if enabled { Message::AuthenticatorEnabled } else { Message::AuthenticatorDisabled }.text()} }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Begin,
    Enable,
    Disable,
}

impl Step {
    fn action(self) -> Message {
        match self {
            Self::Begin => Message::AuthenticatorBegin,
            Self::Enable => Message::AuthenticatorEnable,
            Self::Disable => Message::AuthenticatorDisable,
        }
    }

    fn error(self) -> Message {
        match self {
            Self::Begin => Message::AuthenticatorBeginError,
            Self::Enable => Message::AuthenticatorEnableError,
            Self::Disable => Message::AuthenticatorDisableError,
        }
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Cancelled,
    Applied,
    Refreshed,
}

#[component]
fn Draft(enabled: bool, close: EventHandler<Outcome>) -> Element {
    // Only this mounted draft owns the setup key. Password and code live in the
    // inputs until submit; the request task is scoped to this component as well.
    let mut seed = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut failures = use_signal(|| 0_u32);
    let step = if enabled {
        Step::Disable
    } else if seed.read().is_some() {
        Step::Enable
    } else {
        Step::Begin
    };
    let retry = failures() != 0;

    rsx! {
        if let Some(key) = seed.read().as_ref() {
            div { class: "settings-form-fields",
                p { tabindex: "-1", onmounted: focus_field, {Message::AuthenticatorSetupHint.text()} }
                strong { {Message::AuthenticatorSetupKey.text()} }
                code { id: "authenticator-key", class: "authenticator-key", dir: "ltr", tabindex: "0", "{key}" }
                p { class: "section-description", {Message::AuthenticatorKeyWarning.text()} }
            }
        }
        if step == Step::Disable {
            p { id: "authenticator-disable-hint", {Message::AuthenticatorDisableHint.text()} }
        }
        // Outside a dialog this method does not navigate or send native form data.
        form { method: "dialog", aria_labelledby: "authenticator-title",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                let password = form_value(&event, "current-password");
                let code = form_value(&event, "code");
                busy.set(true);

                spawn(async move {
                    let result = match step {
                        Step::Begin => api::auth::begin_authenticator(password).await.map(Some),
                        Step::Enable => api::auth::enable_authenticator(code).await.map(|()| None),
                        Step::Disable => api::auth::disable_authenticator(password, code).await.map(|()| None),
                    };
                    match result {
                        Ok(Some(key)) => { failures.set(0); seed.set(Some(key)); }
                        Ok(None) => close.call(Outcome::Applied),
                        // A mutation may have succeeded even if its response was lost.
                        Err(_) => match api::auth::authenticator_enabled().await {
                            Ok(active) if active != enabled => close.call(Outcome::Refreshed),
                            _ => failures += 1,
                        },
                    }
                    busy.set(false);
                });
            },
            {rsx! { Credentials { key: "{step:?}-{failures}", step, retry, busy: busy() } }}
            if retry && !busy() {
                p { id: "authenticator-error", class: "error-notice", role: "alert", {step.error().text()} }
            }
            div { class: "settings-save",
                button { id: "authenticator-cancel", r#type: "button", class: "button button-secondary", disabled: busy(),
                    onclick: move |_| close.call(Outcome::Cancelled), {Message::AuthenticatorCancel.text()}
                }
                button { id: "authenticator-submit", r#type: "submit", class: "button button-primary", disabled: busy(),
                    {if busy() { Message::AuthenticatorBusy } else { step.action() }.text()}
                }
            }
        }
    }
}

#[component]
fn Credentials(step: Step, retry: bool, busy: bool) -> Element {
    rsx! {
        fieldset { class: "settings-form-fields", disabled: busy, aria_labelledby: "authenticator-title",
            if step != Step::Enable {
                label { r#for: "authenticator-password", {Message::ChangePasswordCurrent.text()} }
                input { id: "authenticator-password", name: "current-password", r#type: "password",
                    required: true, autocomplete: "current-password", onmounted: focus_field,
                    aria_describedby: if retry { Some("authenticator-error") } else { (step == Step::Disable).then_some("authenticator-disable-hint") },
                }
            }
            if step != Step::Begin {
                label { r#for: "authenticator-code", {Message::LoginOtpLabel.text()} }
                input { id: "authenticator-code", name: "code", r#type: "text", required: true,
                    inputmode: "numeric", autocomplete: "one-time-code", maxlength: 6, pattern: OTP_INPUT_PATTERN,
                    aria_describedby: if retry { "authenticator-code-hint authenticator-error" } else { "authenticator-code-hint" },
                    onmounted: move |event| { if step == Step::Enable && retry { focus_field(event); } },
                }
                p { id: "authenticator-code-hint", class: "section-description", {Message::LoginOtpHint.text()} }
            }
        }
    }
}

fn form_value(event: &FormEvent, name: &str) -> String {
    match event.get_first(name) {
        Some(dioxus::html::FormValue::Text(value)) => value,
        _ => String::new(),
    }
}

fn focus_field(event: MountedEvent) {
    spawn(async move {
        let _ = event.data().set_focus(true).await;
    });
}
