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

#[component]
pub(super) fn EmojiAdmin() -> Element {
    rsx! { EmojiRegistration {} EmojiImportForm {} EmojiMetadataForm {} EmojiMetadataList {} }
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
                result.set(Some(upload.map(|_| name).map_err(|e| e.to_string())));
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
                result.set(Some(imported.map(|metadata| metadata.name).map_err(|e| e.to_string())));
                busy.set(false);
            });
        },
            h2 { {Message::EmojiImport.text()} }
            label { r#for: "emoji-import-name", {Message::EmojiName.text()} }
            input { id: "emoji-import-name", maxlength: "100", pattern: "[A-Za-z0-9_]+", required: true,
                placeholder: Message::EmojiNameHint.text(), disabled: busy(), value: "{name}",
                oninput: move |e| name.set(e.value()) }
            label { r#for: "emoji-import-origin", {Message::EmojiOrigin.text()} }
            input { id: "emoji-import-origin", r#type: "url", placeholder: "https://social.example",
                disabled: busy(), value: "{origin}", oninput: move |ev| origin.set(ev.value()) }
            button { class: "button", r#type: "button", disabled: busy() || origin.read().trim().is_empty() || !crate::models::is_emoji_name(&name.read()),
                onclick: move |_| {
                    busy.set(true);
                    result.set(None);
                    spawn(async move {
                        match api::remote_emoji_detail(origin(), name()).await {
                            Ok(item) => {
                                url.set(item.url); category.set(item.category.unwrap_or_default());
                                aliases.set(item.aliases.join(", ")); license.set(item.license.unwrap_or_default());
                                sensitive.set(item.sensitive); local_only.set(item.local_only);
                                allowed_roles.set(item.allowed_roles.join(", "));
                            }
                            Err(err) => result.set(Some(Err(err.to_string()))),
                        }
                        busy.set(false);
                    });
                }, {Message::EmojiFetchDetail.text()}
            }
            label { r#for: "emoji-import-url", {Message::EmojiImportUrl.text()} }
            input { id: "emoji-import-url", r#type: "url", required: true, disabled: busy(), value: "{url}",
                placeholder: "https://…", oninput: move |e| url.set(e.value()) }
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
fn EmojiMetadataForm() -> Element {
    let mut catalog = use_context::<AppState>().emoji_catalog;
    let mut name = use_signal(String::new);
    let mut loaded = use_signal(String::new);
    let category = use_signal(String::new);
    let aliases = use_signal(String::new);
    let license = use_signal(String::new);
    let allowed_roles = use_signal(String::new);
    let sensitive = use_signal(|| false);
    let local_only = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<String, String>>);
    rsx! {
        form { class: "settings-card emoji-metadata", oninput: move |_| result.set(None), onsubmit: move |event| {
            event.prevent_default();
            if busy() || loaded().is_empty() || loaded() != name() { return; }
            busy.set(true);
            let target = name();
            let input = EmojiMetadataUpdate {
                category: (!category().trim().is_empty()).then_some(category()),
                aliases: split_list(&aliases()),
                license: (!license().trim().is_empty()).then_some(license()),
                sensitive: sensitive(),
                local_only: local_only(),
                allowed_roles: split_list(&allowed_roles()),
            };
            spawn(async move {
                let updated = api::update_emoji_metadata(target.clone(), input).await;
                if updated.is_ok() {
                    catalog.write().invalidate();
                }
                result.set(Some(updated.map(|metadata| metadata.name).map_err(|e| e.to_string())));
                busy.set(false);
            });
        },
            h2 { {Message::EmojiMetadata.text()} }
            label { r#for: "emoji-metadata-name", {Message::EmojiMetadataName.text()} }
            div { class: "emoji-metadata-lookup",
                input { id: "emoji-metadata-name", maxlength: "100", pattern: "[A-Za-z0-9_]+", required: true,
                    placeholder: Message::EmojiNameHint.text(), disabled: busy(), value: "{name}",
                    oninput: move |e| { name.set(e.value()); loaded.set(String::new()); } }
                button { r#type: "button", class: "button button-small", disabled: busy() || name().is_empty(),
                    onclick: {
                        let mut category = category;
                        let mut aliases = aliases;
                        let mut license = license;
                        let mut allowed_roles = allowed_roles;
                        let mut sensitive = sensitive;
                        let mut local_only = local_only;
                        move |_| {
                            let target = name();
                            if busy() { return; }
                            busy.set(true);
                            spawn(async move {
                                match api::emoji_metadata(target).await {
                                    Ok(item) => {
                                        category.set(item.category.unwrap_or_default());
                                        aliases.set(item.aliases.join(", "));
                                        license.set(item.license.unwrap_or_default());
                                        allowed_roles.set(item.allowed_roles.join(", "));
                                        sensitive.set(item.sensitive);
                                        local_only.set(item.local_only);
                                        loaded.set(item.name);
                                        result.set(None);
                                    }
                                    Err(error) => result.set(Some(Err(error.to_string()))),
                                }
                                busy.set(false);
                            });
                        }
                    }, {Message::EmojiMetadataLoad.text()} }
                if !loaded().is_empty() { span { class: "emoji-metadata-loaded", "{loaded()}" } }
            }
            EmojiMetadataFields {
                prefix: "emoji-metadata", disabled: busy(), category, aliases, license,
                allowed_roles, sensitive, local_only,
            }
            p { class: "section-description", {Message::EmojiMetadataHint.text()} }
            div { class: "settings-save",
                match result() {
                    Some(Ok(saved)) => rsx! { span { class: "save-success", role: "status", Check {} {i18n::emoji_metadata_saved(&saved)} } },
                    Some(Err(message)) => rsx! { ErrorNotice { message } },
                    None => rsx! {},
                }
                button { r#type: "submit", class: "button button-primary", disabled: busy() || loaded().is_empty() || loaded() != name(),
                    {Message::EmojiMetadataUpdate.text()}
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

#[component]
fn EmojiMetadataList() -> Element {
    let mut query = use_signal(String::new);
    let mut cursor = use_signal(|| None::<String>);
    let catalog = use_context::<AppState>().emoji_catalog;
    let resource = use_resource(move || async move {
        drop(catalog.read());
        api::admin_emojis(cursor(), (!query().trim().is_empty()).then_some(query())).await
    });
    rsx! {
        section { class: "settings-card emoji-metadata-list", aria_label: Message::EmojiMetadata.text(),
            h2 { {Message::EmojiMetadataList.text()} }
            input { r#type: "search", aria_label: Message::EmojiPickerSearchLabel.text(),
                placeholder: Message::EmojiPickerSearchPlaceholder.text(), maxlength: "100", value: "{query}",
                oninput: move |event| { query.set(event.value()); cursor.set(None); } }
            match resource() {
                None => rsx! { p { class: "section-description", role: "status", {Message::EmojiLoading.text()} } },
                Some(Err(error)) => rsx! { ErrorNotice { message: error.to_string() } },
                Some(Ok(page)) => rsx! {
                    if page.emojis.is_empty() {
                        p { class: "section-description", {Message::EmojiCustomEmpty.text()} }
                    } else {
                        ul { class: "emoji-metadata-items",
                            for item in page.emojis {
                                li { key: "{item.name}", class: "emoji-metadata-item",
                                    img { class: "emoji-catalog-image", src: "/emoji-icons/{item.name}", alt: "", loading: "lazy" }
                                    div { class: "emoji-metadata-detail",
                                        strong { ":{item.name}:" }
                                        if let Some(category) = item.category { span { {Message::EmojiCategory.text()} ": " "{category}" } }
                                        if let Some(license) = item.license { span { {Message::EmojiLicense.text()} ": " "{license}" } }
                                        if !item.aliases.is_empty() { span { {Message::EmojiAliases.text()} ": " {item.aliases.join(", ")} } }
                                        if !item.allowed_roles.is_empty() { span { {Message::EmojiAllowedRoles.text()} ": " {item.allowed_roles.join(", ")} } }
                                        if item.sensitive { span { {Message::EmojiSensitive.text()} } }
                                        if item.local_only { span { {Message::EmojiLocalOnly.text()} } }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(next) = page.next_cursor {
                        button { r#type: "button", class: "button button-small", disabled: cursor().as_deref() == Some(next.as_str()),
                            onclick: move |_| cursor.set(Some(next.clone())), {Message::EmojiNext.text()} }
                    }
                },
            }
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
