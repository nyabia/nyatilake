mod emojis;
pub(crate) use emojis::emoji_review_route;
mod extensions;
mod membership;
mod monitoring;
mod reports;
mod rules;
mod site_icon;

use super::{i18n::Message, pages::commit_api_error, route_query, shared::*, AppState, Route};
use crate::{
    api,
    models::{
        membership::AccountMediaQuota,
        note_id::{app_db_id, app_path_id},
        site::{
            display_site_short_name, SiteInfo, SiteSettings, SiteSettingsGroup,
            DEFAULT_DISPLAY_TIMEZONE, DEFAULT_SITE_SHORT_NAME, DEFAULT_SOFTWARE_URL,
        },
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{
    Activity, Archive, ArrowLeft, Check, Package, ScrollText, Settings2, Sticker, Ticket, Users,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdminSection {
    #[default]
    General,
    Policies,
    Storage,
    Members,
    Reports,
    Invitations,
    Emojis,
    Extensions,
    Monitoring,
}

impl AdminSection {
    const ALL: [Self; 9] = [
        Self::General,
        Self::Policies,
        Self::Storage,
        Self::Members,
        Self::Reports,
        Self::Invitations,
        Self::Emojis,
        Self::Extensions,
        Self::Monitoring,
    ];

    fn route(self) -> Route {
        Route::Admin {
            query: AdminQuery {
                section: self,
                ..Default::default()
            },
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Policies => "policies",
            Self::Storage => "storage",
            Self::Members => "members",
            Self::Reports => "reports",
            Self::Invitations => "invitations",
            Self::Emojis => "emojis",
            Self::Extensions => "extensions",
            Self::Monitoring => "monitoring",
        }
    }

    fn title(self) -> String {
        match self {
            Self::General => Message::AdminGeneral,
            Self::Policies => Message::AdminPolicies,
            Self::Storage => Message::AdminStorage,
            Self::Members => Message::AdminMembers,
            Self::Reports => Message::AdminReports,
            Self::Invitations => Message::AdminInvitations,
            Self::Emojis => Message::EmojiCatalog,
            Self::Extensions => Message::AdminExtensions,
            Self::Monitoring => Message::AdminMonitoring,
        }
        .text()
    }

    fn icon(self) -> Element {
        match self {
            Self::General => rsx! { Settings2 {} },
            Self::Policies => rsx! { ScrollText {} },
            Self::Storage => rsx! { Archive {} },
            Self::Members => rsx! { Users {} },
            Self::Reports => rsx! { lucide_dioxus::Shield {} },
            Self::Invitations => rsx! { Ticket {} },
            Self::Emojis => rsx! { Sticker {} },
            Self::Extensions => rsx! { Package {} },
            Self::Monitoring => rsx! { Activity {} },
        }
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminQuery {
    pub(super) section: AdminSection,
    emoji: emojis::EmojiQuery,
    addin: String,
    member: String,
}

impl From<&str> for AdminQuery {
    fn from(query: &str) -> Self {
        let mut result = Self::default();
        for (key, value) in route_query::pairs(query) {
            if key == "section" {
                result.section = value.parse().unwrap_or_default();
            } else if key == "member" {
                result.member = app_db_id(value).into_owned();
            } else if key == "addin" {
                result.addin = value.into_owned();
            } else {
                result.emoji.set_field(&key, &value);
            }
        }

        if result.section != AdminSection::Members {
            result.member.clear();
        }
        if result.section != AdminSection::Extensions {
            result.addin.clear();
        }
        if result.section == AdminSection::Emojis {
            result.emoji.normalize();
        } else {
            result.emoji = emojis::EmojiQuery::default();
        }
        result
    }
}

impl std::fmt::Display for AdminQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [tab, q, group, emoji] = self.emoji.fields();
        let member = app_path_id(&self.member);
        route_query::write_pairs(
            f,
            [
                ("section", self.section.slug()),
                ("addin", self.addin.as_str()),
                ("member", member.as_ref()),
                ("tab", tab),
                ("q", q),
                ("group", group),
                ("emoji", emoji),
            ],
        )
    }
}

#[component]
pub fn Admin(section: AdminSection) -> Element {
    let can_administer = use_context::<AppState>()
        .account
        .read()
        .as_ref()
        .is_some_and(|account| account.is_admin);
    rsx! {
        document::Meta { name: "robots", content: "noindex" }
        main { class: "admin-content settings-screen",
            if can_administer {
                AdminWorkspace { section }
            } else {
                div { class: "admin-restricted",
                    Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} "앱으로 돌아가기" }
                    ErrorNotice { message: Message::AdminRestricted.text() }
                }
            }
        }
    }
}

pub(super) fn member_route(id: &str) -> Route {
    Route::Admin {
        query: AdminQuery {
            section: AdminSection::Members,
            member: id.to_owned(),
            ..Default::default()
        },
    }
}

fn addin_route(id: &str) -> Route {
    Route::Admin {
        query: AdminQuery {
            section: AdminSection::Extensions,
            addin: id.to_owned(),
            ..Default::default()
        },
    }
}

fn tab_icon(icon: crate::contracts::extension_admin::AdminTabIcon) -> Element {
    use crate::contracts::extension_admin::AdminTabIcon::*;
    match icon {
        Package => rsx! { lucide_dioxus::Package {} },
        ListChecks => rsx! { lucide_dioxus::ListChecks {} },
        Settings => rsx! { Settings2 {} },
        Shield => rsx! { lucide_dioxus::Shield {} },
    }
}

#[component]
fn AdminWorkspace(section: AdminSection) -> Element {
    let state = use_context::<AppState>();
    let packages = use_resource(move || {
        let _ = (state.extension_revision)();
        api::extension_admin::list()
    });
    let id = match use_route::<Route>() {
        Route::Admin { query } => query.addin,
        _ => String::new(),
    };
    let catalog = packages.read();
    let tabs = catalog
        .as_ref()
        .and_then(|v| v.as_ref().ok())
        .into_iter()
        .flatten()
        .filter_map(|item| item.admin_page.as_ref().map(|page| (item, page)));
    let selected = tabs.clone().find(|(item, _)| item.id == id);
    let title = selected.map_or_else(|| section.title(), |(_, p)| p.label.clone());
    rsx! {
        div { class: if selected.is_some() { "settings-grid admin-addin-workspace" } else { "settings-grid" },
            SettingsNavigation { title: Message::AdminHeading.text(),
                div { class: "settings-nav-return",
                    SettingsNavigationLink { to: Route::Timeline {}, label: "앱으로 돌아가기", ArrowLeft {} }
                }
                for item in AdminSection::ALL {
                    SettingsNavigationLink { key: "{item}", to: item.route(), label: item.title(),
                        selected: id.is_empty() && item == section, {item.icon()}
                    }
                }
                for (item, page) in tabs {
                    SettingsNavigationLink { key: "{item.id}", to: addin_route(&item.id),
                        label: page.label.clone(), selected: item.id == id, {tab_icon(page.icon)}
                    }
                }
            }
            section { class: "settings-panel", aria_label: "{title}",
                if let Some((item, page)) = selected {
                    {
                        let scope = format!("/admin/addins/{}/{}/", item.id, item.digest);
                        rsx! {
                            AdminAddinFrame { key: "{item.id}:{item.digest}", title: page.label.clone(),
                                src: format!("{scope}{}", page.entry), scope }
                        }
                    }
                } else if !id.is_empty() {
                    if catalog.is_none() {
                        Loading {}
                    } else if let Some(Err(err)) = catalog.as_ref() {
                        ErrorNotice { message: err.to_string() }
                    } else {
                        ErrorNotice { message: "사용할 수 없는 애드인 설정입니다." }
                    }
                } else {
                    SuspenseBoundary { fallback: |_| rsx! { Loading {} },
                        match section {
                            AdminSection::Members => rsx! { membership::Members {} },
                            AdminSection::Reports => rsx! { reports::Reports {} },
                            AdminSection::Invitations => rsx! { membership::Invitations {} },
                            AdminSection::Monitoring => rsx! { monitoring::Monitoring {} },
                            AdminSection::Extensions => rsx! { extensions::Extensions { packages } },
                            AdminSection::Emojis => rsx! { emojis::EmojiAdmin {} },
                            _ => rsx! { SiteSettingsForm { key: "{section}", section } },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AdminAddinFrame(title: String, src: String, scope: String) -> Element {
    const FRAME_ID: &str = "admin-addin-frame";
    let mut theme = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *theme.peek() {
            let _ = eval.send(());
        }
    });

    rsx! {
        iframe { id: FRAME_ID, class: "admin-addin-frame", title, src,
            onmounted: move |_| {
                let eval = document::eval(include_str!("admin/addin_theme.js"));
                let _ = eval.send((FRAME_ID, &scope));
                theme.set(Some(eval));
            }
        }
    }
}

#[component]
fn SiteSettingsForm(section: AdminSection) -> Element {
    let resource = use_server_future(api::site::site_settings)?;
    match resource() {
        Some(Ok(settings)) => match section {
            AdminSection::Emojis
            | AdminSection::Extensions
            | AdminSection::Members
            | AdminSection::Reports
            | AdminSection::Invitations
            | AdminSection::Monitoring => rsx! {},
            AdminSection::Storage => rsx! {
                SiteEditor { key: "{section}", initial: settings, group: SiteSettingsGroup::Storage }
                AccountQuotaForm {}
            },
            AdminSection::General | AdminSection::Policies => rsx! {
                SiteEditor { key: "{section}", initial: settings, group: if section == AdminSection::Policies { SiteSettingsGroup::Policies } else { SiteSettingsGroup::General } }
                if section == AdminSection::General { site_icon::SiteIconEditor {} }
            },
        },
        Some(Err(error)) => {
            commit_api_error(&error);
            rsx! { ErrorNotice { message: error.to_string() } }
        }
        None => rsx! { Loading {} },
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
    let site = use_site_info();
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
                    match api::site::update_site_settings(input, Some(group)).await {
                        Ok(settings) => {
                            apply_saved_settings(site, &settings).await;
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
                label { r#for: "site-short-name", {Message::AdminShortName.text()} }
                input { id: "site-short-name", placeholder: DEFAULT_SITE_SHORT_NAME,
                    aria_describedby: "site-short-name-hint", value: draft.read().short_name.as_deref().unwrap_or(""),
                    disabled: busy(), oninput: move |e| draft.write().short_name = Some(e.value()) }
                p { class: "section-description", id: "site-short-name-hint", {Message::AdminShortNameHint.text()} }
                label { r#for: "site-description", "서버 소개" }
                textarea { id: "site-description", rows: "3", maxlength: "2000", value: "{draft.read().description}", disabled: busy(), oninput: move |e| draft.write().description = e.value() }
                label { r#for: "site-software-url", {Message::AdminSoftwareUrl.text()} }
                input { id: "site-software-url", r#type: "url", placeholder: DEFAULT_SOFTWARE_URL,
                    aria_describedby: "site-software-url-hint", value: draft.read().software_url.as_deref().unwrap_or(""),
                    disabled: busy(), oninput: move |e| draft.write().software_url = Some(e.value()) }
                p { class: "section-description", id: "site-software-url-hint", {Message::AdminSoftwareUrlHint.text()} }
                label { r#for: "site-display-timezone", {Message::AdminDisplayTimezone.text()} }
                SearchSelect {
                    id: "site-display-timezone", label: Message::AdminDisplayTimezone.text(),
                    placeholder: Message::AdminDisplayTimezoneSearch.text(), described_by: "site-display-timezone-hint",
                    value: draft.read().display_timezone.as_deref().unwrap_or(DEFAULT_DISPLAY_TIMEZONE).to_owned(),
                    disabled: busy(), search: display_timezone_choices,
                    on_select: move |timezone| { draft.write().display_timezone = Some(timezone); saved.set(false); },
                }
                p { class: "section-description", id: "site-display-timezone-hint", {Message::AdminDisplayTimezoneHint.text()} }
                label { class: "registration-setting", r#for: "registration-open",
                    input { id: "registration-open", r#type: "checkbox", checked: draft.read().registration_open.unwrap_or(false),
                        disabled: busy(), onchange: move |e| { draft.write().registration_open = Some(e.checked()); saved.set(false); } }
                    {super::i18n::Message::OpenRegistration.text()}
                }
            }
            if group == SiteSettingsGroup::Policies {
                h2 { "{Message::AdminPolicies.text()}" }
                p { class: "section-description", "내용을 입력한 항목만 별도 페이지로 공개하고 메인에서 링크합니다." }
                label { r#for: "site-rules", {Message::AdminRulesIntroduction.text()} }
                textarea { id: "site-rules", rows: "7", value: "{draft.read().rules}", disabled: busy(), oninput: move |e| draft.write().rules = e.value() }
                rules::RulesEditor { draft, busy: busy(), on_change: move |_| saved.set(false) }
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

async fn apply_saved_settings(
    mut site: Signal<Option<Result<SiteInfo, ServerFnError>>>,
    settings: &SiteSettings,
) {
    let fresh = api::site::site_info().await;
    if !site.peek().as_ref().is_some_and(Result::is_ok) {
        site.set(Some(fresh));
        return;
    }

    // The icon has an independent write path. A settings response must never
    // replace it, even if a newer upload completed while the form was saving.
    let mut cached = site.write();
    if let Some(Ok(current)) = cached.as_mut() {
        current.name.clone_from(&settings.name);
        current.short_name = display_site_short_name(settings.short_name.clone());
        current.description.clone_from(&settings.description);
        current.software_url = settings
            .software_url
            .clone()
            .unwrap_or_else(|| DEFAULT_SOFTWARE_URL.to_owned());
        current.display_timezone = settings
            .display_timezone
            .clone()
            .unwrap_or_else(|| DEFAULT_DISPLAY_TIMEZONE.to_owned());

        current.has_rules = !settings.rules.trim().is_empty()
            || settings
                .rule_entries
                .as_ref()
                .is_some_and(|entries| !entries.is_empty());
        current.has_terms = !settings.terms.is_empty();
        current.has_privacy = !settings.privacy.is_empty();
        if let Ok(fresh) = fresh {
            current.registration_open = fresh.registration_open;
        } else if settings.registration_open == Some(false) {
            current.registration_open = false;
        }
        current.initial_setup = false;
    }
}

fn display_timezone_choices((query, limit): (String, usize)) -> Vec<String> {
    let seoul = chrono_tz::Asia::Seoul.name();
    let query = query.trim().replace(' ', "_");
    if query.is_empty() {
        return [DEFAULT_DISPLAY_TIMEZONE, seoul]
            .into_iter()
            .take(limit)
            .map(str::to_owned)
            .collect();
    }

    let zones = chrono_tz::TZ_VARIANTS
        .iter()
        .copied()
        .map(chrono_tz::Tz::name);
    let exact = if "서울".starts_with(query.as_str()) {
        Some(seoul)
    } else {
        zones.clone().find(|zone| zone.eq_ignore_ascii_case(&query))
    };
    let query = query.as_bytes();
    exact
        .into_iter()
        .chain(zones.filter(|zone| {
            Some(*zone) != exact
                && zone
                    .as_bytes()
                    .windows(query.len())
                    .any(|window| window.eq_ignore_ascii_case(query))
        }))
        .take(limit)
        .map(str::to_owned)
        .collect()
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
                message.set(match api::settings::set_media_quota(target.clone(), quota).await {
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
