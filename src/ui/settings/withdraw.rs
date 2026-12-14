use super::{api, AppState, ErrorNotice, Loading, Message};
use crate::ui::shared::{authenticator_code, form_value, AuthenticatorField, CurrentPasswordField};
use dioxus::prelude::*;

#[component]
pub(super) fn WithdrawSettings(username: String) -> Element {
    let mut editing = use_signal(|| false);
    rsx! {
        section { class: "settings-card", aria_labelledby: "withdraw-title",
            h3 { id: "withdraw-title", {Message::WithdrawAccount.text()} }
            p { id: "withdraw-warning", {Message::WithdrawWarning.text()} }
            if editing() {
                WithdrawForm { username, cancel: move |()| editing.set(false) }
            } else {
                button { id: "withdraw-open", class: "button button-secondary", r#type: "button",
                    onclick: move |_| editing.set(true), {Message::WithdrawAccount.text()}
                }
            }
        }
    }
}

#[component]
fn WithdrawForm(username: String, cancel: EventHandler<()>) -> Element {
    let mut status = use_resource(api::auth::authenticator_enabled);
    let mut busy = use_signal(|| false);
    let mut confirmed = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let state = use_context::<AppState>();
    let enabled = match status() {
        Some(Ok(enabled)) => enabled,
        Some(Err(_)) => {
            return rsx! {
                ErrorNotice { message: Message::AuthenticatorUnavailable.text() }
                button { id: "withdraw-retry", class: "button", r#type: "button", onclick: move |_| status.restart(),
                    {Message::AuthenticatorRetry.text()}
                }
                button { id: "withdraw-cancel", class: "button button-secondary", r#type: "button", onclick: move |_| cancel.call(()),
                    {Message::AuthenticatorCancel.text()}
                }
            }
        }
        None => return rsx! { Loading {} },
    };

    rsx! {
        form { method: "post", aria_labelledby: "withdraw-title", aria_describedby: "withdraw-warning",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() || !confirmed() { return; }
                let account = form_value(&event, "account");
                let password = form_value(&event, "current-password");
                let code = authenticator_code(&event);
                let revision = *state.viewer_revision.peek();
                busy.set(true);
                error.set(None);
                dioxus::core::spawn_forever(async move {
                    match api::auth::withdraw(account, password, code, true).await {
                        Ok(()) => {
                            if revision == *state.viewer_revision.peek() {
                                state.set_account(None);
                            }
                        }
                        Err(err) => {
                            if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                            if let Ok(mut busy) = busy.try_write() { *busy = false; }
                        }
                    }
                });
            },
            fieldset { class: "settings-form-fields", disabled: busy(),
                input { r#type: "text", name: "username", autocomplete: "username", value: "{username}", hidden: true, readonly: true }
                label { r#for: "withdraw-username", {Message::WithdrawUsername.text()} }
                input { id: "withdraw-username", name: "account", r#type: "text", required: true, autocomplete: "off", autocapitalize: "none" }
                CurrentPasswordField { id: "withdraw-password", busy: busy() }
                if enabled { AuthenticatorField { id: "withdraw-code", busy: busy() } }
                label { r#for: "withdraw-confirm",
                    input { id: "withdraw-confirm", name: "confirm", r#type: "checkbox", required: true,
                        checked: confirmed(), onchange: move |event| confirmed.set(event.checked()) }
                    {Message::WithdrawConfirm.text()}
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            div { class: "settings-save",
                button { id: "withdraw-cancel", r#type: "button", class: "button button-secondary", disabled: busy(),
                    onclick: move |_| cancel.call(()), {Message::AuthenticatorCancel.text()}
                }
                button { id: "withdraw-submit", r#type: "submit", class: "button button-primary", disabled: busy() || !confirmed(),
                    {if busy() { Message::WithdrawBusy } else { Message::WithdrawSubmit }.text()}
                }
            }
        }
    }
}
