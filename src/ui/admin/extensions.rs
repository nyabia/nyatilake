mod operations;
mod signup_captcha;
use super::{commit_api_error, ErrorNotice, Loading, Message};
use crate::api::extension_admin::{self, Package};
use dioxus::prelude::*;

#[component]
pub(super) fn Extensions() -> Element {
    let state = use_context::<crate::ui::AppState>();
    let mut packages = use_server_future(move || {
        let _ = (state.extension_revision)();
        extension_admin::list()
    })?;
    let mut captcha = use_server_future(move || {
        let _ = (state.extension_revision)();
        crate::api::signup_captcha::admin_captcha()
    })?;
    rsx! {
        h2 { {Message::AdminExtensions.text()} }
        p { {Message::ExtensionInstallHint.text()} }
        signup_captcha::CaptchaSettings { config: captcha }
        match packages() {
            Some(Ok(items)) if items.is_empty() => rsx! { p { {Message::ExtensionsEmpty.text()} } },
            Some(Ok(items)) => rsx! {
                for item in items {
                    PackageCard { key: "{item.id}", package: item, reload: move |_| {
                        packages.restart();
                        captcha.restart();
                    } }
                }
            },
            Some(Err(err)) => { commit_api_error(&err); rsx! { ErrorNotice { message: err.to_string() } } },
            None => rsx! { Loading {} },
        }
    }
}

#[component]
fn PackageCard(package: Package, reload: EventHandler<()>) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let enabled = package.enabled;
    let id = package.id.clone();
    let digest = package.digest.clone();
    rsx! {
        section { class: "settings-card",
            h3 { "{package.name} · {package.version}" }
            p { code { "{package.id}" } }
            dl { class: "storage-details",
                div { dt { "SHA-256" } dd { code { "{package.digest}" } } }
                div { dt { {Message::ExtensionState.text()} } dd { {if enabled {Message::ExtensionActive} else {Message::ExtensionInactive}.text()} } }
                div { dt { {Message::ExtensionCapabilities.text()} } dd { {package.capabilities.join(", ")} } }
                if let Some(action) = package.attachment {
                    div { dt { "{action.label}" } dd { code { "{action.url}" } } }
                }
                if !package.properties.is_empty() {
                    div { dt { {Message::PublicProfileFields.text()} } dd { for iri in package.properties { div { "{iri}" } } } }
                }
            }
            if let Some(page) = package.admin_page {
                p { class: "warning", {Message::AdminPageSameOriginWarning.text()} }
                a { class: "button", href: "/admin/addins/{package.id}/{package.digest}/{page.entry}", {Message::AdminPageOpen.text()} }
            }
            for point in package.operations {
                operations::OperationsPanel { id: package.id.clone(), digest: package.digest.clone(), point }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            button { class: "button", r#type: "button", disabled: busy(), onclick: move |_| {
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
                        Err(err) => error.set(Some(err.to_string())),
                    }
                    reload.call(());
                    busy.set(false);
                });
            }, {if enabled {Message::ExtensionDisable} else {Message::ExtensionEnable}.text()} }
        }
    }
}
