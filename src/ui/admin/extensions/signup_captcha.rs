use super::{commit_api_error, ErrorNotice, Loading, Message};
use crate::{
    api::signup_captcha,
    contracts::auth::{AdminCaptcha, CaptchaSelection},
};
use dioxus::prelude::*;

#[component]
pub(super) fn CaptchaSettings(config: Resource<Result<AdminCaptcha, ServerFnError>>) -> Element {
    rsx! {
        section { class: "settings-card",
            match config() {
                Some(Ok(policy)) => {
                    let status = if policy.ready {
                        Message::AdminCaptchaActive
                    } else if policy.selection.is_some() {
                        Message::AdminCaptchaBlocked
                    } else {
                        Message::AdminCaptchaOff
                    };
                    let current = policy.selection.as_ref().and_then(|selection| {
                        policy.packages.iter().find(|item| item.id == selection.package_id)
                    }).map(|item| item.provider.name());
                    rsx! {
                        crate::ui::shared::NativeDisclosure { key: "{policy.revision}", class: "package-captcha", label: rsx! {
                            strong { {Message::AdminCaptchaTitle.text()} }
                            span { class: if !policy.ready && policy.selection.is_some() { "admin-badge is-danger" } else { "admin-badge" },
                                {status.text()}
                                if let Some(name) = current { " · {name}" }
                            }
                        },
                            p { class: "section-description", {Message::AdminCaptchaHint.text()} }
                            CaptchaForm { policy, reload: config }
                        }
                    }
                },
                Some(Err(err)) => {
                    commit_api_error(&err);
                    rsx! { ErrorNotice { message: err.to_string() } }
                }
                None => rsx! { Loading {} },
            }
        }
    }
}

#[component]
fn CaptchaForm(
    policy: AdminCaptcha,
    mut reload: Resource<Result<AdminCaptcha, ServerFnError>>,
) -> Element {
    let mut provider_id = use_signal(|| {
        policy
            .selection
            .as_ref()
            .map(|selection| selection.package_id.clone())
            .unwrap_or_default()
    });
    let mut site_key = use_signal(|| {
        policy
            .selection
            .as_ref()
            .map(|selection| selection.site_key.clone())
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let selected_id = provider_id();
    let selected = policy.packages.iter().find(|item| item.id == selected_id);
    let missing_current = policy.selection.as_ref().filter(|current| {
        !policy
            .packages
            .iter()
            .any(|item| item.id == current.package_id)
    });
    let local_quiz =
        selected.is_some_and(|item| item.provider == crate::extensions::CaptchaProvider::LocalQuiz);
    let selectable = selected.is_some_and(|item| item.enabled && item.secret_ready)
        && (local_quiz || policy.widget_origin.is_some());
    let next = selected
        .filter(|_| selectable)
        .map(|item| (item.id.clone(), item.digest.clone()));
    let saved = policy.selection.clone();
    let revision = policy.revision;
    let can_save = !busy() && (selected_id.is_empty() || selectable);

    rsx! {
        if local_quiz {
            p { class: "section-description", {Message::AdminCaptchaQuizHint.text()} }
        } else if selected.is_some() {
            if let Some(origin) = &policy.widget_origin {
                p { {Message::AdminCaptchaOrigin.text()} " " code { "{origin}" } }
            } else {
                p { class: "section-description", {Message::AdminCaptchaOriginMissing.text()} }
            }
        }
        if policy.packages.is_empty() {
            p { class: "section-description", {Message::AdminCaptchaInstall.text()} }
        }
        form { class: "signup-captcha-settings", method: "post",
            onsubmit: move |event| {
                event.prevent_default();
                if !can_save || busy() { return; }
                let selection = next.as_ref().map(|(id, digest)| CaptchaSelection {
                    package_id: id.clone(), package_digest: digest.clone(), site_key: site_key().trim().to_owned(),
                });
                let revision = revision.clone();
                busy.set(true);
                error.set(None);
                spawn(async move {
                    match signup_captcha::update_captcha(revision, selection).await {
                        Ok(()) => reload.restart(),
                        Err(err) => {
                            commit_api_error(&err);
                            error.set(Some(err.to_string()));
                        }
                    }
                    busy.set(false);
                });
            },
            label { r#for: "signup-captcha-provider", {Message::AdminCaptchaProvider.text()} }
            select { id: "signup-captcha-provider", disabled: busy(),
                onchange: move |event| {
                    let value = event.value();
                    site_key.set(saved.as_ref().filter(|selection| selection.package_id == value)
                        .map(|selection| selection.site_key.clone()).unwrap_or_default());
                    provider_id.set(value);
                    error.set(None);
                },
                option { value: "", selected: selected_id.is_empty(), {Message::AdminCaptchaOff.text()} }
                if let Some(current) = missing_current {
                    option { value: current.package_id.clone(), selected: selected_id == current.package_id,
                        {Message::AdminCaptchaPackageUnavailable.text()}
                    }
                }
                for item in &policy.packages {
                    option { key: "{item.id}", value: item.id.clone(), selected: selected_id == item.id,
                        {item.provider.name()} " · {item.id}"
                    }
                }
            }
            if let Some(item) = selected {
                if !item.enabled {
                    p { class: "section-description", {Message::AdminCaptchaPackageUnavailable.text()} }
                }
                if !item.secret_ready && !local_quiz {
                    p { class: "section-description", {Message::AdminCaptchaSecretMissing.text()} }
                }
                if !local_quiz {
                    label { r#for: "signup-captcha-site-key", {Message::AdminCaptchaSiteKey.text()} }
                    input { id: "signup-captcha-site-key", value: site_key(), maxlength: 128, required: true,
                        disabled: !selectable || busy(), autocomplete: "off", spellcheck: false,
                        oninput: move |event| site_key.set(event.value()),
                    }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            button { class: "button button-primary", r#type: "submit", disabled: !can_save,
                {Message::AdminCaptchaSave.text()}
            }
        }
    }
}
