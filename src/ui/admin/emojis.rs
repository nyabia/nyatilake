use crate::{
    api,
    models::emoji::{EmojiImport, EmojiMetadataUpdate},
    ui::{
        i18n::{self, Message},
        route_query::search_term,
        shared::{ErrorNotice, QuerySearchForm},
        AppState, Route,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::Check;

mod catalog;
mod editor;
mod local;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Local,
    Remote,
    Upload,
    Manual,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct EmojiQuery {
    tab: Section,
    q: String,
    group: String,
    selected: String,
}

pub(crate) fn emoji_review_route(key: &str) -> Option<Route> {
    let choice = catalog::Choice::parse(key)?;
    Some(
        EmojiQuery {
            tab: if choice.host.is_some() {
                Section::Remote
            } else {
                Section::Local
            },
            selected: key.to_owned(),
            ..Default::default()
        }
        .route(),
    )
}

impl EmojiQuery {
    pub(super) fn set_field(&mut self, key: &str, value: &str) {
        match key {
            "tab" => {
                self.tab = match value {
                    "remote" => Section::Remote,
                    "upload" => Section::Upload,
                    "manual" => Section::Manual,
                    _ => Section::Local,
                }
            }
            "q" => self.q = search_term(value),
            "emoji" if catalog::Choice::parse(value).is_some() => self.selected = value.to_owned(),
            "group"
                if value == "u"
                    || value
                        .strip_prefix("c:")
                        .is_some_and(|name| !name.is_empty()) =>
            {
                self.group = value.to_owned();
            }
            _ => {}
        }
    }

    pub(super) fn normalize(&mut self) {
        if !matches!(self.tab, Section::Local | Section::Remote)
            || (self.tab == Section::Remote) != self.selected.contains('@')
        {
            self.selected.clear();
        }
        if self.tab != Section::Local {
            self.group.clear();
        }
        if matches!(self.tab, Section::Upload | Section::Manual) {
            self.q.clear();
        }
    }

    pub(super) fn fields(&self) -> [&str; 4] {
        let tab = match self.tab {
            Section::Local => "",
            Section::Remote => "remote",
            Section::Upload => "upload",
            Section::Manual => "manual",
        };
        [tab, &self.q, &self.group, &self.selected]
    }

    fn list_route(&self) -> Route {
        Self {
            selected: String::new(),
            ..self.clone()
        }
        .route()
    }

    fn select(&self, selected: String) -> Route {
        Self {
            selected,
            ..self.clone()
        }
        .route()
    }

    fn route(self) -> Route {
        Route::Admin {
            query: super::AdminQuery {
                section: super::AdminSection::Emojis,
                emoji: self,
                ..Default::default()
            },
        }
    }

    fn local_params(&self) -> (Option<String>, Option<String>, Option<bool>) {
        (
            (!self.q.is_empty()).then(|| self.q.clone()),
            self.group.strip_prefix("c:").map(str::to_owned),
            (self.group == "u").then_some(true),
        )
    }
}

#[component]
pub(super) fn EmojiAdmin() -> Element {
    let query = match use_route::<Route>() {
        Route::Admin { query } => query.emoji,
        _ => EmojiQuery::default(),
    };
    let view_key = query.list_route().to_string();
    let busy = use_signal(|| false);
    rsx! {
        nav { class: "query-tabs emoji-admin-nav", aria_label: Message::EmojiCatalog.text(),
            for (target, label, id) in [
                (Section::Local, Message::EmojiLocalCatalog, "emoji-admin-local"),
                (Section::Remote, Message::EmojiRemoteCatalog, "emoji-admin-remote"),
                (Section::Upload, Message::EmojiRegister, "emoji-admin-upload"),
                (Section::Manual, Message::EmojiManualImport, "emoji-admin-manual"),
            ] {
                if busy() {
                    span { id, class: "query-tab", aria_disabled: "true",
                        aria_current: (query.tab == target).then_some("page"), {label.text()} }
                } else {
                    Link { key: "{id}", id, class: "query-tab", aria_current: (query.tab == target).then_some("page"),
                        to: if query.tab == target { query.list_route() } else { EmojiQuery { tab: target, ..Default::default() }.route() },
                        {label.text()}
                    }
                }
            }
        }
        match query.tab {
            Section::Local => rsx! { local::LocalCatalog { key: "{view_key}", busy, query } },
            Section::Remote => rsx! { catalog::Catalog { key: "{view_key}", query } },
            Section::Upload => rsx! { EmojiRegistration {} },
            Section::Manual => rsx! { EmojiImportForm {} },
        }
    }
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
                let imported = api::emojis::import_emoji(input).await;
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
            button { class: "button", r#type: "button", disabled: busy() || origin.read().trim().is_empty() || !crate::models::emoji::is_emoji_name(&name.read()),
                onclick: move |_| {
                    busy.set(true);
                    result.set(None);
                    spawn(async move {
                        match api::emojis::remote_emoji_detail(origin(), name()).await {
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
