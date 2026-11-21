mod membership;

use super::{i18n::Message, pages::commit_api_error, shared::*, AppState, Route};
use crate::{
    api,
    models::{AccountMediaQuota, SiteSettings, SiteSettingsGroup, DEFAULT_SOFTWARE_URL},
};
use dioxus::prelude::*;
use lucide_dioxus::{ArrowLeft, Check};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminSection {
    General,
    Policies,
    Storage,
    Members,
    Invitations,
    Emojis,
}

impl AdminSection {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Policies,
        Self::Storage,
        Self::Members,
        Self::Invitations,
        Self::Emojis,
    ];

    fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Policies => "policies",
            Self::Storage => "storage",
            Self::Members => "members",
            Self::Invitations => "invitations",
            Self::Emojis => "emojis",
        }
    }

    fn title(self) -> String {
        match self {
            Self::General => Message::AdminGeneral,
            Self::Policies => Message::AdminPolicies,
            Self::Storage => Message::AdminStorage,
            Self::Members => Message::AdminMembers,
            Self::Invitations => Message::AdminInvitations,
            Self::Emojis => Message::EmojiCatalog,
        }
        .text()
    }
}

impl std::fmt::Display for AdminSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.slug())
    }
}

impl std::str::FromStr for AdminSection {
    type Err = &'static str;

    fn from_str(slug: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|section| section.slug() == slug)
            .ok_or("unknown admin section")
    }
}

#[component]
pub fn Admin(section: AdminSection) -> Element {
    let title = section.title();
    let admin = Message::AdminHeading.text();
    let can_administer = use_context::<AppState>()
        .account
        .read()
        .as_ref()
        .is_some_and(|account| account.is_admin);
    rsx! {
        document::Title { "{title} · {admin} · NyatiLake" }
        document::Meta { name: "robots", content: "noindex" }
        main { class: "public-content admin-content settings-screen",
            Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} "앱으로" }
            h1 { class: "admin-heading", "{admin}" }
            if can_administer {
                div { class: "settings-grid",
                    nav { class: "settings-nav", aria_label: "{admin}",
                        for item in AdminSection::ALL {
                            Link { key: "{item}", to: if item == AdminSection::General { Route::Admin {} } else { Route::AdminSection { section: item } },
                                aria_current: (item == section).then_some("page"), "{item.title()}" }
                        }
                    }
                    section { class: "settings-panel", aria_label: "{title}",
                        SuspenseBoundary { fallback: |_| rsx! { Loading {} },
                            match section {
                                AdminSection::Members => rsx! { membership::Members {} },
                                AdminSection::Invitations => rsx! { membership::Invitations {} },
                                _ => rsx! { SiteSettingsForm { key: "{section}", section } },
                            }
                        }
                    }
                }
            } else {
                ErrorNotice { message: Message::AdminRestricted.text() }
            }
        }
    }
}

#[component]
fn SiteSettingsForm(section: AdminSection) -> Element {
    let resource = use_server_future(api::site_settings)?;
    match resource() {
        Some(Ok(settings)) => match section {
            AdminSection::Emojis => rsx! { EmojiRegistration {} },
            AdminSection::Members | AdminSection::Invitations => rsx! {},
            AdminSection::Storage => rsx! {
                SiteEditor { key: "{section}", initial: settings, group: SiteSettingsGroup::Storage }
                AccountQuotaForm {}
            },
            AdminSection::General | AdminSection::Policies => rsx! {
                SiteEditor { key: "{section}", initial: settings, group: if section == AdminSection::Policies { SiteSettingsGroup::Policies } else { SiteSettingsGroup::General } }
            },
        },
        Some(Err(error)) => {
            commit_api_error(&error);
            rsx! { ErrorNotice { message: error.to_string() } }
        }
        None => rsx! { Loading {} },
    }
}

#[component]
fn EmojiRegistration() -> Element {
    let mut catalog = use_context::<AppState>().emoji_catalog;
    let mut name = use_signal(String::new);
    let mut category = use_signal(String::new);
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
            let category = category();
            let category = (!category.trim().is_empty()).then_some(category);
            spawn(async move {
                let upload = crate::media_api::register_emoji(name.clone(), category, file.into()).await;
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
            label { r#for: "emoji-category", {Message::EmojiCategory.text()} }
            input { id: "emoji-category", maxlength: "100", disabled: busy(), value: "{category}",
                oninput: move |e| category.set(e.value()) }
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
                    Some(Ok(saved)) => rsx! { span { class: "save-success", role: "status", Check {} {super::i18n::emoji_registered(&saved)} } },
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuotaUnit {
    Bytes,
    Kib,
    Mib,
    Gib,
}

impl QuotaUnit {
    const UNITS: [Self; 4] = [Self::Bytes, Self::Kib, Self::Mib, Self::Gib];

    fn label(self) -> &'static str {
        match self {
            Self::Bytes => "바이트",
            Self::Kib => "KiB",
            Self::Mib => "MiB",
            Self::Gib => "GiB",
        }
    }

    fn bytes(self) -> i64 {
        match self {
            Self::Bytes => 1,
            Self::Kib => 1024,
            Self::Mib => 1024 * 1024,
            Self::Gib => 1024 * 1024 * 1024,
        }
    }
}

struct QuotaAmount {
    value: String,
    unit: QuotaUnit,
}

impl QuotaAmount {
    fn new(bytes: Option<i64>) -> Self {
        let unit = bytes
            .filter(|bytes| *bytes != 0)
            .and_then(|bytes| {
                QuotaUnit::UNITS
                    .into_iter()
                    .rev()
                    .find(|unit| bytes % unit.bytes() == 0)
            })
            .unwrap_or(QuotaUnit::Mib);
        let value = bytes
            .map(|bytes| (bytes / unit.bytes()).to_string())
            .unwrap_or_default();
        Self { value, unit }
    }

    fn bytes(&self) -> Result<i64, &'static str> {
        if self.value.is_empty() || !self.value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("0 이상의 정수를 입력해 주세요.");
        }
        self.value
            .parse::<i64>()
            .ok()
            .and_then(|amount| amount.checked_mul(self.unit.bytes()))
            .ok_or("입력한 용량이 첨부 한도의 범위를 벗어났습니다.")
    }
}

#[component]
fn QuotaAmountField(
    id: &'static str,
    label: &'static str,
    mut amount: Signal<QuotaAmount>,
    disabled: bool,
    #[props(default)] required: bool,
) -> Element {
    let unit_id = format!("{id}-unit");
    let unit = amount.read().unit;
    rsx! {
        div { class: "quota-amount-field",
            div { class: "settings-field",
                label { r#for: id, "{label}" }
                input { id, inputmode: "numeric", required, disabled,
                    placeholder: if required { "" } else { "제한 없음" },
                    value: "{amount.read().value}", oninput: move |e| amount.write().value = e.value()
                }
            }
            div { class: "settings-field",
                label { r#for: "{unit_id}", "단위" }
                select { id: "{unit_id}", disabled, value: unit.label(),
                    onchange: move |e| {
                        let label = e.value();
                        if let Some(unit) = QuotaUnit::UNITS.into_iter().find(|unit| unit.label() == label) {
                            amount.write().unit = unit;
                        }
                    },
                    for option in QuotaUnit::UNITS {
                        option { value: option.label(), selected: option == unit, "{option.label()}" }
                    }
                }
            }
        }
    }
}

#[component]
fn SiteEditor(initial: SiteSettings, group: SiteSettingsGroup) -> Element {
    let mut site = use_site_info();
    let initial_quota = initial.default_media_quota_bytes;
    let quota = use_signal(move || QuotaAmount::new(initial_quota));
    let mut draft = use_signal(|| initial);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card site-editor",
            oninput: move |_| saved.set(false),
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                let mut input = draft();
                if group == SiteSettingsGroup::Storage {
                    input.default_media_quota_bytes = if quota.read().value.is_empty() {
                        None
                    } else {
                        match quota.read().bytes() {
                            Ok(limit) => Some(limit),
                            Err(message) => { error.set(Some(message.into())); return; }
                        }
                    };
                }
                busy.set(true);
                saved.set(false);
                error.set(None);
                spawn(async move {
                    match api::update_site_settings(input, Some(group)).await {
                        Ok(settings) => {
                            site.set(Some(Ok(crate::models::SiteInfo {
                                name: settings.name.clone(),
                                description: settings.description.clone(),
                                software_url: settings
                                    .software_url
                                    .clone()
                                    .unwrap_or_else(|| DEFAULT_SOFTWARE_URL.to_owned()),
                                has_rules: !settings.rules.is_empty(),
                                has_terms: !settings.terms.is_empty(),
                                has_privacy: !settings.privacy.is_empty(),
                                registration_open: settings.registration_open.unwrap_or(false),
                                initial_setup: false,
                            })));
                            draft.set(settings);
                            saved.set(true);
                        }
                        Err(err) => error.set(Some(err.to_string())),
                    }
                    busy.set(false);
                });
            },
            if group == SiteSettingsGroup::General {
                h2 { "{Message::AdminGeneral.text()}" }
                label { r#for: "site-name", "서버 이름" }
                input { id: "site-name", maxlength: "100", value: "{draft.read().name}", disabled: busy(), oninput: move |e| draft.write().name = e.value() }
                label { r#for: "site-description", "서버 소개" }
                textarea { id: "site-description", rows: "3", maxlength: "2000", value: "{draft.read().description}", disabled: busy(), oninput: move |e| draft.write().description = e.value() }
                label { r#for: "site-software-url", {Message::AdminSoftwareUrl.text()} }
                input { id: "site-software-url", r#type: "url", placeholder: DEFAULT_SOFTWARE_URL,
                    aria_describedby: "site-software-url-hint", value: draft.read().software_url.as_deref().unwrap_or(""),
                    disabled: busy(), oninput: move |e| draft.write().software_url = Some(e.value()) }
                p { class: "section-description", id: "site-software-url-hint", {Message::AdminSoftwareUrlHint.text()} }
                label { class: "registration-setting", r#for: "registration-open",
                    input { id: "registration-open", r#type: "checkbox", checked: draft.read().registration_open.unwrap_or(false),
                        disabled: busy(), onchange: move |e| { draft.write().registration_open = Some(e.checked()); saved.set(false); } }
                    {super::i18n::Message::OpenRegistration.text()}
                }
            }
            if group == SiteSettingsGroup::Policies {
                h2 { "{Message::AdminPolicies.text()}" }
                p { class: "section-description", "내용을 입력한 항목만 별도 페이지로 공개하고 메인에서 링크합니다." }
                label { r#for: "site-rules", "서버 규칙" }
                textarea { id: "site-rules", rows: "7", value: "{draft.read().rules}", disabled: busy(), oninput: move |e| draft.write().rules = e.value() }
                label { r#for: "site-terms", "이용약관" }
                textarea { id: "site-terms", rows: "10", value: "{draft.read().terms}", disabled: busy(), oninput: move |e| draft.write().terms = e.value() }
                label { r#for: "site-privacy", "개인정보처리방침" }
                textarea { id: "site-privacy", rows: "10", value: "{draft.read().privacy}", disabled: busy(), oninput: move |e| draft.write().privacy = e.value() }
            }
            if group == SiteSettingsGroup::Storage {
                h2 { "{Message::AdminStorage.text()}" }
                QuotaAmountField { id: "default-quota", label: "계정당 기본 첨부 한도", amount: quota, disabled: busy() }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            div { class: "settings-save",
                if saved() { span { class: "save-success", role: "status", Check {} "저장했습니다" } }
                button { class: "button button-primary", r#type: "submit", disabled: busy(), if busy() { "저장 중" } else { "서버 설정 저장" } }
            }
        }
    }
}

#[component]
fn AccountQuotaForm() -> Element {
    let mut username = use_signal(String::new);
    let mut mode = use_signal(|| "inherit".to_owned());
    let quota_amount = use_signal(|| QuotaAmount::new(None));
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    rsx! {
        form { class: "settings-card quota-editor", oninput: move |_| message.set(String::new()), onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            let quota = match mode.read().as_str() {
                "inherit" => AccountMediaQuota::Inherit,
                "unlimited" => AccountMediaQuota::Unlimited,
                _ => match quota_amount.read().bytes() {
                    Ok(bytes) => AccountMediaQuota::Bytes(bytes),
                    Err(error) => { message.set(error.into()); return; }
                }
            };
            busy.set(true);
            let target = username();
            spawn(async move {
                message.set(match api::set_media_quota(target.clone(), quota).await {
                    Ok(()) => format!("@{target}의 첨부 한도를 저장했습니다."),
                    Err(err) => err.to_string(),
                });
                busy.set(false);
            });
        },
            h2 { "사용자별 첨부 한도" }
            div { class: "account-quota-fields",
                div { class: "settings-field",
                    label { r#for: "quota-account", "로컬 사용자 이름" }
                    input { id: "quota-account", required: true, maxlength: "32", value: "{username}", disabled: busy(), oninput: move |e| username.set(e.value()) }
                }
                div { class: "settings-field",
                    label { r#for: "quota-mode", "적용할 한도" }
                    select { id: "quota-mode", value: "{mode}", disabled: busy(), onchange: move |e| { mode.set(e.value()); message.set(String::new()); },
                        option { value: "inherit", "서버 기본값" }
                        option { value: "unlimited", "제한 없음" }
                        option { value: "bytes", "용량 지정" }
                    }
                }
            }
            if mode.read().as_str() == "bytes" {
                QuotaAmountField { id: "quota-bytes", label: "누적 용량", amount: quota_amount, disabled: busy(), required: true }
            }
            div { class: "settings-save",
                span { role: "status", "{message}" }
                button { class: "button button-primary", r#type: "submit", disabled: busy(), if busy() { "저장 중" } else { "사용자 한도 저장" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_keeps_exact_byte_values() {
        for (bytes, expected) in [
            (0, QuotaUnit::Mib),
            (65536, QuotaUnit::Kib),
            (64 * 1024 * 1024, QuotaUnit::Mib),
            (2 * 1024 * 1024 * 1024, QuotaUnit::Gib),
            (9007199254740993, QuotaUnit::Bytes),
            (i64::MAX, QuotaUnit::Bytes),
        ] {
            let amount = QuotaAmount::new(Some(bytes));
            assert!(amount.unit == expected);
            assert_eq!(amount.bytes(), Ok(bytes));
        }
    }

    #[test]
    fn quota_rejects_invalid_values_and_overflow() {
        let mut amount = QuotaAmount::new(None);
        assert!(amount.unit == QuotaUnit::Mib);
        for invalid in ["", "-1", "1.5", "1e3", "9223372036854775808"] {
            amount.value = invalid.into();
            assert!(amount.bytes().is_err(), "{invalid}");
        }
        amount.value = i64::MAX.to_string();
        assert!(amount.bytes().is_err());
    }
}
