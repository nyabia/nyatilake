use super::{api, ErrorNotice, Message};
use crate::{
    contracts::auth::EmailProof,
    ui::pages::auth::email::{
        email_error, form_value, requires_authenticator, EmailAddressField,
        EmailAuthenticatorField, EmailCodeField,
    },
};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Bind,
    Remove,
}

#[component]
pub(super) fn RecoveryEmailSettings(account_id: String) -> Element {
    let mut settings = use_resource(api::auth::email_settings);
    let mut editor = use_signal(|| None::<Editor>);
    let mut result = use_signal(|| None::<Message>);
    let on_save = use_callback(move |message| {
        editor.set(None);
        result.set(Some(message));
        settings.restart();
    });
    let on_cancel = use_callback(move |()| editor.set(None));
    let Some(loaded) = settings() else {
        return rsx! {};
    };
    let status = match loaded {
        Ok(status) => status,
        Err(_) => {
            return rsx! {
                section { class: "settings-card", aria_labelledby: "account-email-title",
                    h3 { id: "account-email-title", {Message::AccountEmail.text()} }
                    ErrorNotice { message: Message::EmailUnavailable.text() }
                    button { r#type: "button", class: "button button-secondary", onclick: move |_| settings.restart(),
                        {Message::AuthenticatorRetry.text()}
                    }
                }
            }
        }
    };
    if !status.enabled && status.address.is_none() && result().is_none() {
        return rsx! {};
    }
    let has_address = status.address.is_some();
    rsx! {
        section { id: "recovery-email", class: "settings-card", aria_labelledby: "account-email-title",
            h3 { id: "account-email-title", {Message::AccountEmail.text()} }
            p { class: "section-description", {Message::AccountEmailHint.text()} }
            if let Some(address) = status.address.as_ref() {
                p { class: "email-current", bdi { "{address}" } span { {Message::AccountEmailVerified.text()} } }
            } else {
                p { {Message::AccountEmailNone.text()} }
            }
            if !status.enabled { p { class: "section-description", {Message::AccountEmailPaused.text()} } }
            if let Some(message) = result() { p { role: "status", class: "save-success", {message.text()} } }
            match (editor(), status.address.as_ref()) {
                (Some(Editor::Bind), _) if status.enabled => rsx! {
                    BindingEditor { account_id, authenticator: status.authenticator, on_save, on_cancel }
                },
                (Some(Editor::Remove), Some(address)) => rsx! {
                    RemoveEditor { account_id, address: address.clone(), authenticator: status.authenticator, on_save, on_cancel }
                },
                _ => rsx! {
                    div { class: "email-actions",
                        if status.enabled {
                            button { r#type: "button", class: "button button-secondary", onclick: move |_| {
                                    editor.set(Some(Editor::Bind)); result.set(None);
                                },
                                {if has_address { Message::AccountEmailChange } else { Message::AccountEmailAdd }.text()}
                            }
                        }
                        if has_address {
                            button { r#type: "button", class: "button button-secondary", onclick: move |_| {
                                    editor.set(Some(Editor::Remove)); result.set(None);
                                },
                                {Message::AccountEmailRemove.text()}
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn BindingEditor(
    account_id: String,
    authenticator: bool,
    on_save: EventHandler<Message>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut staged = use_signal(|| None::<(String, String)>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut force_otp = use_signal(|| false);
    let working = busy();
    let needs_otp = authenticator || force_otp();
    let binding_owner = account_id.clone();
    let issue = use_callback(move |address: String| {
        if busy() {
            return;
        }
        let account_id = binding_owner.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::auth::begin_email_binding(account_id, address.clone()).await {
                Ok(id) => staged.set(Some((address, id))),
                Err(err) => error.set(Some(email_error(&err))),
            }
            busy.set(false);
        });
    });

    rsx! {
        if let Some((address, challenge)) = staged() {
            p { class: "section-description", role: "status", {Message::EmailCodeSent.text()} }
            p { class: "email-current", bdi { "{address}" } }
            form { class: "email-form", method: "post",
                onsubmit: move |event| {
                    event.prevent_default();
                    if busy() { return; }
                    let account_id = account_id.clone();
                    let proof = EmailProof { challenge: challenge.clone(), code: form_value(&event, "email-code") };
                    let password = form_value(&event, "current-password");
                    let code = needs_otp.then(|| form_value(&event, "otp"));
                    busy.set(true);
                    error.set(None);
                    spawn(async move {
                        match api::auth::verify_email_binding(account_id, proof, password, code).await {
                            Ok(_) => { on_save.call(Message::AccountEmailSaved); return; }
                            Err(err) => {
                                if requires_authenticator(&err) { force_otp.set(true); }
                                error.set(Some(email_error(&err)));
                            }
                        }
                        busy.set(false);
                    });
                },
                EmailCodeField { id: "bind-email-code", busy: working }
                CurrentPasswordField { id: "bind-email-password", busy: working }
                if needs_otp { EmailAuthenticatorField { id: "bind-email-otp", busy: working } }
                if let Some(message) = error() { ErrorNotice { message } }
                EditorActions { busy: working, action: Message::AccountEmailSave, on_cancel }
            }
            button { r#type: "button", class: "button button-secondary", disabled: working,
                onclick: move |_| { staged.set(None); error.set(None); },
                {Message::EmailChangeAddress.text()}
            }
        } else {
            form { class: "email-form", method: "post",
                onsubmit: move |event| { event.prevent_default(); issue.call(form_value(&event, "email")); },
                EmailAddressField { id: "bind-email", busy: working, focus: true }
                if let Some(message) = error() { ErrorNotice { message } }
                EditorActions { busy: working, action: if working { Message::EmailSending } else { Message::EmailSendCode }, on_cancel }
            }
        }
    }
}

#[component]
fn RemoveEditor(
    account_id: String,
    address: String,
    authenticator: bool,
    on_save: EventHandler<Message>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut force_otp = use_signal(|| false);
    let needs_otp = authenticator || force_otp();
    let working = busy();
    rsx! {
        form { class: "email-form", method: "post",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                let account_id = account_id.clone();
                let address = address.clone();
                let password = form_value(&event, "current-password");
                let code = needs_otp.then(|| form_value(&event, "otp"));
                busy.set(true);
                error.set(None);
                spawn(async move {
                    match api::auth::remove_email_binding(account_id, address, password, code).await {
                        Ok(()) => { on_save.call(Message::AccountEmailRemoved); return; }
                        Err(err) => {
                            if requires_authenticator(&err) { force_otp.set(true); }
                            error.set(Some(email_error(&err)));
                        }
                    }
                    busy.set(false);
                });
            },
            p { id: "remove-email-hint", class: "section-description", {Message::AccountEmailRemoveHint.text()} }
            CurrentPasswordField { id: "remove-email-password", busy: working }
            if needs_otp { EmailAuthenticatorField { id: "remove-email-otp", busy: working } }
            if let Some(message) = error() { ErrorNotice { message } }
            EditorActions { busy: working, action: Message::AccountEmailRemove, on_cancel }
        }
    }
}

#[component]
fn CurrentPasswordField(id: &'static str, busy: bool) -> Element {
    rsx! {
        div { class: "login-field",
            label { r#for: id, {Message::ChangePasswordCurrent.text()} }
            input { id, name: "current-password", r#type: "password", autocomplete: "current-password", required: true, readonly: busy }
        }
    }
}

#[component]
fn EditorActions(busy: bool, action: Message, on_cancel: EventHandler<()>) -> Element {
    rsx! {
        div { class: "email-actions",
            button { r#type: "submit", class: "button button-primary", disabled: busy, {action.text()} }
            button { r#type: "button", class: "button button-secondary", disabled: busy, onclick: move |_| on_cancel.call(()),
                {Message::AuthenticatorCancel.text()}
            }
        }
    }
}
