use crate::{
    api,
    models::{EmojiImport, EmojiMetadataUpdate},
    ui::{
        i18n::{self, Message},
        shared::ErrorNotice,
        AppState,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::Check;

mod catalog;
mod editor;

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Remote,
    Local,
    Upload,
    Manual,
}

#[component]
pub(super) fn EmojiAdmin() -> Element {
    let mut section = use_signal(|| Section::Remote);
    rsx! {
        nav { class: "emoji-admin-nav", aria_label: Message::EmojiCatalog.text(),
            for (target, label) in [
                (Section::Remote, Message::EmojiRemoteCatalog), (Section::Local, Message::EmojiLocalCatalog),
                (Section::Upload, Message::EmojiRegister), (Section::Manual, Message::EmojiManualImport)
            ] {
                button { r#type: "button", class: "button button-small",
                    aria_pressed: section() == target, onclick: move |_| section.set(target), {label.text()} }
            }
        }
        match section() {
            Section::Remote => rsx! { RemoteCatalog {} },
            Section::Local => rsx! { LocalCatalog {} },
            Section::Upload => rsx! { EmojiRegistration {} },
            Section::Manual => rsx! { EmojiImportForm {} },
        }
    }
}

// Separate component types so switching tabs replaces the scope instead of
// reusing it. `Catalog` reads `remote` when its resource is first mounted, so a
// reused scope would keep the old tab's query, page cursor, selection, and rows.
#[component]
fn RemoteCatalog() -> Element {
    rsx! { catalog::Catalog { remote: true } }
}

#[component]
fn LocalCatalog() -> Element {
    rsx! { catalog::Catalog { remote: false } }
}

#[component]
fn EmojiRegistration() -> Element {
    let mut catalog = use_context::<AppState>().emoji_catalog;
    let mut name = use_signal(String::new);
    let category = use_signal(String::new);
    let aliases = use_signal(String::new);
    let license = use_signal(String::new);
    let allowed_roles = use_signal(String::new);
    let sensitive = use_signal(|| false);
    let local_only = use_signal(|| false);
    let mut file = use_signal(|| None::<dioxus::html::FileData>);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<String, String>>);
    rsx! {
        form { class: "settings-card emoji-registration", oninput: move |_| result.set(None), onsubmit: move |event| {
            event.prevent_default();
            let Some(file) = file() else { return };
            if busy() { return; }
            busy.set(true);
            let name = name();
            let category = (!category().trim().is_empty()).then_some(category());
            let aliases = (!aliases().trim().is_empty()).then_some(aliases());
            let license = (!license().trim().is_empty()).then_some(license());
            let allowed_roles = (!allowed_roles().trim().is_empty()).then_some(allowed_roles());
            let sensitive = sensitive();
            let local_only = local_only();
            spawn(async move {
                let upload = crate::media_api::register_emoji(
                    name.clone(), category, aliases, license, Some(sensitive), Some(local_only), allowed_roles, file.into(),
                ).await;
                if upload.is_ok() {
                    catalog.write().invalidate();
                }
                result.set(Some(upload.map(|_| name).map_err(|err| error_text(&err))));
                busy.set(false);
            });
        },
            h2 { {Message::EmojiCatalog.text()} }
            label { r#for: "emoji-shortcode", {Message::EmojiName.text()} }
            input { id: "emoji-shortcode", maxlength: "100", pattern: "[A-Za-z0-9_]+", required: true,
                placeholder: Message::EmojiNameHint.text(), disabled: busy(), value: "{name}",
                oninput: move |e| name.set(e.value()) }
            EmojiMetadataFields {
                prefix: "emoji-register", disabled: busy(), category, aliases, license,
                allowed_roles, sensitive, local_only,
            }
            div { class: "emoji-file-selection",
                label { class: "button button-small profile-image-picker",
                    {Message::EmojiImage.text()}
                    input { id: "emoji-file", r#type: "file", aria_label: Message::EmojiImage.text(), required: true, disabled: busy(),
                        accept: ".gif,.png,.apng,.jpg,.jpeg,.webp", onchange: move |e| file.set(e.files().first().cloned()) }
                }
                if let Some(selected) = file() { span { "{selected.name()}" } }
            }
            p { class: "section-description", {Message::EmojiRegistrationHint.text()} }
            div { class: "settings-save",
                match result() {
                    Some(Ok(saved)) => rsx! { span { class: "save-success", role: "status", Check {} {i18n::emoji_registered(&saved)} } },
                    Some(Err(message)) => rsx! { ErrorNotice { message } },
                    None => rsx! {},
                }
                button { r#type: "submit", class: "button button-primary", disabled: busy(),
                    if busy() { {Message::EmojiRegistering.text()} } else { {Message::EmojiRegister.text()} }
                }
            }
        }
    }
}

#[component]
fn EmojiImportForm() -> Element {
    let mut catalog = use_context::<AppState>().emoji_catalog;
    let mut name = use_signal(String::new);
    let mut url = use_signal(String::new);
    let mut origin = use_signal(String::new);
    let mut category = use_signal(String::new);
    let mut aliases = use_signal(String::new);
    let mut license = use_signal(String::new);
    let mut allowed_roles = use_signal(String::new);
    let mut sensitive = use_signal(|| false);
    let mut local_only = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<String, String>>);
    let mut detail_loaded = use_signal(|| false);
    rsx! {
        form { class: "settings-card emoji-import", oninput: move |_| result.set(None), onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            busy.set(true);
            let input = EmojiImport {
                name: name(),
                url: url(),
                category: (!category().trim().is_empty()).then_some(category()),
                aliases: split_list(&aliases()),
                license: (!license().trim().is_empty()).then_some(license()),
                sensitive: sensitive(),
                local_only: local_only(),
                allowed_roles: split_list(&allowed_roles()),
            };
            spawn(async move {
                let imported = api::import_emoji(input).await;
                if imported.is_ok() {
                    catalog.write().invalidate();
                }
                result.set(Some(imported.map(|metadata| metadata.name).map_err(|err| error_text(&err))));
                busy.set(false);
            });
        },
            h2 { {Message::EmojiImport.text()} }
            label { r#for: "emoji-import-name", {Message::EmojiName.text()} }
            input { id: "emoji-import-name", maxlength: "100", pattern: "[A-Za-z0-9_]+", required: true,
                placeholder: Message::EmojiNameHint.text(), disabled: busy(), value: "{name}",
                oninput: move |e| {
                    name.set(e.value());
                    license.set(String::new());
                    detail_loaded.set(false);
                } }
            label { r#for: "emoji-import-origin", {Message::EmojiOrigin.text()} }
            input { id: "emoji-import-origin", r#type: "url", placeholder: "https://social.example",
                disabled: busy(), value: "{origin}", oninput: move |e| {
                    origin.set(e.value());
                    license.set(String::new());
                    detail_loaded.set(false);
                } }
            button { class: "button", r#type: "button", disabled: busy() || origin.read().trim().is_empty() || !crate::models::is_emoji_name(&name.read()),
                onclick: move |_| {
                    busy.set(true);
                    result.set(None);
                    spawn(async move {
                        match api::remote_emoji_detail(origin(), name()).await {
                            Ok(item) => {
                                if url.read().as_str() != item.url || (!detail_loaded() && license.read().is_empty()) {
                                    license.set(item.license.unwrap_or_default());
                                }
                                detail_loaded.set(true);
                                url.set(item.url); category.set(item.category.unwrap_or_default());
                                aliases.set(item.aliases.join(", "));
                                sensitive.set(item.sensitive); local_only.set(item.local_only);
                                allowed_roles.set(item.allowed_roles.join(", "));
                            }
                            Err(err) => result.set(Some(Err(error_text(&err)))),
                        }
                        busy.set(false);
                    });
                }, {Message::EmojiFetchDetail.text()}
            }
            label { r#for: "emoji-import-url", {Message::EmojiImportUrl.text()} }
            input { id: "emoji-import-url", r#type: "url", required: true, disabled: busy(), value: "{url}",
                placeholder: "https://…", oninput: move |e| {
                    url.set(e.value());
                    license.set(String::new());
                    detail_loaded.set(false);
                } }
            EmojiMetadataFields {
                prefix: "emoji-import", disabled: busy(), category, aliases, license,
                allowed_roles, sensitive, local_only,
            }
            p { class: "section-description", {Message::EmojiImportHint.text()} }
            div { class: "settings-save",
                match result() {
                    Some(Ok(saved)) => rsx! { span { class: "save-success", role: "status", Check {} {i18n::emoji_imported(&saved)} } },
                    Some(Err(message)) => rsx! { ErrorNotice { message } },
                    None => rsx! {},
                }
                button { r#type: "submit", class: "button button-primary", disabled: busy(),
                    if busy() { {Message::EmojiImporting.text()} } else { {Message::EmojiImport.text()} }
                }
            }
        }
    }
}

#[component]
fn EmojiMetadataFields(
    prefix: String,
    mut category: Signal<String>,
    mut aliases: Signal<String>,
    mut license: Signal<String>,
    mut allowed_roles: Signal<String>,
    mut sensitive: Signal<bool>,
    mut local_only: Signal<bool>,
    disabled: bool,
) -> Element {
    let category_id = format!("{prefix}-category");
    let aliases_id = format!("{prefix}-aliases");
    let license_id = format!("{prefix}-license");
    let roles_id = format!("{prefix}-roles");
    rsx! {
        label { r#for: "{category_id}", {Message::EmojiCategory.text()} }
        input { id: "{category_id}", maxlength: "100", disabled, value: "{category}",
            oninput: move |e| category.set(e.value()) }
        label { r#for: "{aliases_id}", {Message::EmojiAliases.text()} }
        input { id: "{aliases_id}", maxlength: "5000", disabled, value: "{aliases}",
            placeholder: "parrot,party_parrot", oninput: move |e| aliases.set(e.value()) }
        label { r#for: "{license_id}", {Message::EmojiLicense.text()} }
        input { id: "{license_id}", maxlength: "1024", disabled, value: "{license}",
            oninput: move |e| license.set(e.value()) }
        label { r#for: "{roles_id}", {Message::EmojiAllowedRoles.text()} }
        input { id: "{roles_id}", maxlength: "6400", disabled, value: "{allowed_roles}",
            placeholder: "role-id-1, role-id-2", oninput: move |e| allowed_roles.set(e.value()) }
        p { class: "section-description", {Message::EmojiRoleHint.text()} }
        label { class: "composer-checkbox",
            input { r#type: "checkbox", checked: sensitive(), disabled,
                onchange: move |e| sensitive.set(e.checked()) }
            {Message::EmojiSensitive.text()}
        }
        label { class: "composer-checkbox",
            input { r#type: "checkbox", checked: local_only(), disabled,
                onchange: move |e| local_only.set(e.checked()) }
            {Message::EmojiLocalOnly.text()}
        }
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn error_text(err: &ServerFnError) -> String {
    match err {
        ServerFnError::ServerError { message, .. } if !message.is_empty() => message.clone(),
        _ => Message::EmojiRequestFailed.text(),
    }
}
