use super::Message;
use dioxus::prelude::*;

const OTP_NAME: &str = "code";

fn text(event: &FormEvent, name: &str) -> Option<String> {
    match event.get_first(name) {
        Some(dioxus::html::FormValue::Text(value)) => Some(value),
        _ => None,
    }
}

pub(in crate::ui) fn form_value(event: &FormEvent, name: &str) -> String {
    text(event, name).unwrap_or_default()
}

pub(in crate::ui) fn authenticator_code(event: &FormEvent) -> Option<String> {
    text(event, OTP_NAME)
}

#[component]
pub(in crate::ui) fn CurrentPasswordField(
    id: &'static str,
    busy: bool,
    described_by: Option<&'static str>,
    on_ready: Option<EventHandler<MountedEvent>>,
) -> Element {
    rsx! {
        label { r#for: id, {Message::ChangePasswordCurrent.text()} }
        input { id, name: "current-password", r#type: "password", autocomplete: "current-password",
            required: true, readonly: busy, aria_describedby: described_by,
            onmounted: move |event| { if let Some(ready) = on_ready { ready.call(event); } },
        }
    }
}

#[component]
pub(in crate::ui) fn AuthenticatorField(
    id: &'static str,
    busy: bool,
    error_id: Option<&'static str>,
    on_ready: Option<EventHandler<MountedEvent>>,
) -> Element {
    let description = match error_id {
        Some(error) => format!("{id}-hint {error}"),
        None => format!("{id}-hint"),
    };
    rsx! {
        label { r#for: id, {Message::LoginOtpLabel.text()} }
        input { id, name: OTP_NAME, r#type: "text", inputmode: "numeric", autocomplete: "one-time-code",
            maxlength: 6, pattern: "[0-9]{{6}}", required: true, readonly: busy,
            aria_describedby: description,
            onmounted: move |event| { if let Some(ready) = on_ready { ready.call(event); } },
        }
        p { id: "{id}-hint", class: "section-description", {Message::LoginOtpHint.text()} }
    }
}
