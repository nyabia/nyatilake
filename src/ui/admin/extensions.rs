mod operations;
mod signup_captcha;
use super::{commit_api_error, Disclosure, ErrorNotice, Loading, Message};
use crate::{api::extension_admin, contracts::extension_admin::Package};
use dioxus::prelude::*;

const FILTERS: [(Option<bool>, Message); 3] = [
    (None, Message::AdminAll),
    (Some(true), Message::ExtensionActive),
    (Some(false), Message::ExtensionInactive),
];

#[component]
pub(super) fn Extensions(mut packages: Resource<Result<Vec<Package>, ServerFnError>>) -> Element {
    let state = use_context::<crate::ui::AppState>();
    let mut captcha = use_server_future(move || {
        let _ = (state.extension_revision)();
        crate::api::signup_captcha::admin_captcha()
    })?;
    let mut search = use_signal(String::new);
    let mut filter = use_signal(|| None::<bool>);
    let pattern = search.read().trim().to_lowercase();
    let current = filter();
    let catalog = packages.read();
    rsx! {
        h2 { {Message::AdminExtensions.text()} }
        signup_captcha::CaptchaSettings { config: captcha }
        match catalog.as_ref() {
            Some(Ok(items)) if items.is_empty() => rsx! { p { {Message::ExtensionsEmpty.text()} } },
            Some(Ok(items)) => {
                let mut matching = items.iter().filter(|item| {
                    current.is_none_or(|enabled| item.enabled == enabled)
                        && (pattern.is_empty() || item.name.to_lowercase().contains(&pattern) || item.id.contains(&pattern))
                }).peekable();
                let empty = matching.peek().is_none();
                rsx! {
                    div { class: "package-toolbar",
                        input { r#type: "search", aria_label: Message::ExtensionSearch.text(), placeholder: Message::ExtensionSearch.text(),
                            value: search(), oninput: move |e| search.set(e.value()) }
                        div { class: "admin-filter-row", role: "group", aria_label: Message::ExtensionState.text(),
                            for (value, label) in FILTERS {
                                button { class: "button button-small", r#type: "button", aria_pressed: current == value,
                                    onclick: move |_| filter.set(value), {label.text()} }
                            }
                        }
                    }
                    if empty { p { role: "status", {Message::ExtensionNotFound.text()} } }
                    for item in matching {
                        PackageCard { key: "{item.id}:{item.digest}", package: item.clone(), reload: move |_| {
                            packages.restart();
                            captcha.restart();
                        } }
                    }
                }
            },
            Some(Err(err)) => { commit_api_error(err); rsx! { ErrorNotice { message: err.to_string() } } },
            None => rsx! { Loading {} },
        }
        p { class: "section-description", {Message::ExtensionInstallHint.text()} }
    }
}

fn capability(name: &str) -> String {
    match name {
        "deck-widget" => Message::ExtensionWidget,
        "link-preview" => Message::ExtensionPreview,
        "signup-captcha" => Message::AdminCaptchaTitle,
        "admin-page" => Message::ExtensionAdminPage,
        "avatar-decorations" => Message::ExtensionDecorations,
        "admin-node-load" => Message::OpsLoad,
        "registration-capacity" => Message::OpsPolicy,
        "composer" => Message::ExtensionComposer,
        "presentation" => Message::ExtensionPresentation,
        "profile" => Message::ExtensionProfile,
        _ => return name.to_owned(),
    }
    .text()
}

#[component]
fn PackageCard(package: Package, reload: EventHandler<()>) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let enabled = package.enabled;
    let id = package.id.clone();
    let digest = package.digest.clone();
    let summary = package
        .capabilities
        .iter()
        .map(|name| capability(name))
        .collect::<Vec<_>>()
        .join(" · ");
    rsx! {
        section { class: "settings-card package-card",
            div { class: "package-heading",
                div { class: "package-title",
                    h3 { "{package.name}" span { class: "section-description", " · v{package.version}" } }
                    span { class: if enabled { "admin-badge is-active" } else { "admin-badge" },
                        {if enabled {Message::ExtensionActive} else {Message::ExtensionInactive}.text()} }
                }
                button { class: "button button-small", r#type: "button", disabled: busy(), onclick: move |_| {
                    if busy() { return; }
                    busy.set(true);
                    error.set(None);
                    let (id, digest) = (id.clone(), digest.clone());
                    spawn(async move {
                        match extension_admin::set_enabled(id, digest, !enabled).await {
                            Ok(()) => {
                                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                crate::ui::cat_display::invalidate();
                            }
                            Err(err) => { commit_api_error(&err); error.set(Some(err.to_string())); }
                        }
                        reload.call(());
                        busy.set(false);
                    });
                }, {if enabled {Message::ExtensionDisable} else {Message::ExtensionEnable}.text()} }
            }
            p { class: "section-description", "{summary}" }
            if let Some(message) = error() { ErrorNotice { message } }
            if enabled && package.admin_page.is_some() {
                p { class: "warning", {Message::AdminPageSameOriginWarning.text()} }
                Link { class: "button button-small", to: super::addin_route(&package.id), {Message::AdminPageOpen.text()} }
            }
            for point in package.operations {
                operations::OperationsPanel { id: package.id.clone(), digest: package.digest.clone(), point }
            }
            Disclosure { class: "package-meta", label: Message::ExtensionInfo.text(),
                dl {
                    dt { "ID" } dd { code { "{package.id}" } }
                    dt { "SHA-256" } dd { code { "{package.digest}" } }
                    dt { {Message::ExtensionCapabilities.text()} } dd { {package.capabilities.join(", ")} }
                    if let Some(action) = package.attachment {
                        dt { "{action.label}" } dd { code { "{action.url}" } }
                    }
                    if !package.properties.is_empty() {
                        dt { {Message::PublicProfileFields.text()} } dd { for iri in package.properties { div { "{iri}" } } }
                    }
                }
            }
        }
    }
}
