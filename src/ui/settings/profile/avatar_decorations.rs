use super::{ErrorNotice, Message, SaveSettings};
use crate::{
    api::avatar_decorations as api,
    extensions::avatar_decorations::{Preset, Settings},
    models::account::Account,
};
use dioxus::prelude::*;

#[component]
pub(super) fn DecorationSettings(account_id: String, updated: EventHandler<Account>) -> Element {
    let mut settings = use_server_future(api::get_settings)?;
    match settings() {
        Some(Ok(Some(initial))) => rsx! { Form { account_id, initial, updated } },
        Some(Err(error)) => rsx! {
            section { class: "settings-card",
                h3 { {Message::ProfileDecorationTitle.text()} }
                ErrorNotice { message: error.to_string() }
                button { r#type: "button", onclick: move |_| settings.restart(), {Message::ProfileReload.text()} }
            }
        },
        _ => rsx! {},
    }
}

#[component]
fn Form(account_id: String, initial: Settings, updated: EventHandler<Account>) -> Element {
    let mut preset = use_signal(|| initial.selected);
    let mut published = use_signal(|| initial.published);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card", aria_labelledby: "avatar-decoration-title", onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            busy.set(true);
            saved.set(false);
            error.set(None);
            let (account_id, choice, publish) = (account_id.clone(), preset(), published());
            spawn(async move {
                match api::save_settings(account_id, choice, choice.is_some() && publish).await {
                    Ok(account) => {
                        updated.call(account);
                        saved.set(true);
                    }
                    Err(failure) => error.set(Some(failure.to_string())),
                }
                busy.set(false);
            });
        },
            h3 { id: "avatar-decoration-title", {Message::ProfileDecorationTitle.text()} }
            p { class: "section-description", {Message::ProfileDecorationHint.text()} }
            div { class: "settings-field",
                label { r#for: "avatar-decoration-preset", {Message::ProfileDecorationChoice.text()} }
                select { id: "avatar-decoration-preset", disabled: busy(),
                    value: preset().map(Preset::id).unwrap_or_default(),
                    onchange: move |event| {
                        let next = Preset::from_id(&event.value());
                        if next.is_none() { published.set(false); }
                        preset.set(next);
                        saved.set(false);
                    },
                    option { value: "", {Message::ProfileDecorationNone.text()} }
                    for option in initial.presets {
                        option { value: option.id(), {label(option).text()} }
                    }
                }
            }
            label { class: "profile-field-check",
                input { r#type: "checkbox", disabled: busy() || preset().is_none(), checked: published(),
                    onchange: move |event| { published.set(event.checked()); saved.set(false); }
                }
                span { {Message::ProfileDecorationPublish.text()} }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: busy(), saved: saved() }
        }
    }
}

fn label(preset: Preset) -> Message {
    match preset {
        Preset::GoldRing => Message::ProfileDecorationGold,
        Preset::MintRing => Message::ProfileDecorationMint,
    }
}
