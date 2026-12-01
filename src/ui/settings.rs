mod profile;

use super::{
    admin::AdminSection,
    i18n::Message,
    image_crop::{CropEditor, CropTarget},
    image_crop_source::{load_owned_image, same_file, stored_image_id},
    search::RemoteProfileLookup, shared::*, AppState, Route,
};
use crate::{api, models::*};
use dioxus::{
    core::spawn_forever,
    html::FileData,
    prelude::{Link, *},
    router::routable::{FromRouteSegments, ToRouteSegments},
};
use lucide_dioxus::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Profile,
    Theme,
    Display,
    Privacy,
    Storage,
    Account,
}

impl SettingsSection {
    const ALL: [Self; 6] = [
        Self::Profile,
        Self::Theme,
        Self::Display,
        Self::Privacy,
        Self::Storage,
        Self::Account,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Profile => "프로필",
            Self::Theme => "테마",
            Self::Display => "화면",
            Self::Privacy => "공개 범위",
            Self::Storage => "첨부 용량",
            Self::Account => "계정",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Theme => "theme",
            Self::Display => "display",
            Self::Privacy => "privacy",
            Self::Storage => "storage",
            Self::Account => "account",
        }
    }
}

impl ToRouteSegments for SettingsSection {
    fn display_route_segments(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Profile => Ok(()),
            section => write!(f, "/{}", section.slug()),
        }
    }
}

impl FromRouteSegments for SettingsSection {
    type Err = &'static str;

    fn from_route_segments(segments: &[&str]) -> Result<Self, Self::Err> {
        match segments {
            [] | ["profile"] => Ok(Self::Profile),
            [slug] => Self::ALL
                .into_iter()
                .find(|section| section.slug() == *slug)
                .ok_or("unknown settings section"),
            _ => Err("unknown settings section"),
        }
    }
}

#[component]
pub(super) fn SettingsScreen(section: SettingsSection) -> Element {
    let state = use_context::<AppState>();
    let title = section.title();
    rsx! {
        document::Title { "{title} · 설정 · NyatiLake" }
        if let Some(account) = (state.account)() {
            div { class: "settings-screen",
                div { class: "settings-grid",
                    nav { class: "settings-nav", aria_label: "설정 메뉴",
                        h1 { "설정" }
                        for item in SettingsSection::ALL {
                            Link { key: "{item.slug()}", to: Route::Settings { section: item }, aria_current: (item == section).then_some("page"),
                                "{item.title()}"
                            }
                        }
                        if account.is_admin {
                            Link { to: Route::AdminSection { section: AdminSection::Emojis },
                                {Message::EmojiAdminLink.text()}
                            }
                        }
                    }
                    section { class: "settings-panel", aria_labelledby: "settings-section-title",
                        h2 { id: "settings-section-title", "{title}" }
                        match section {
                            SettingsSection::Profile => rsx! { profile::ProfileSettings { key: "{account.id}" } },
                            SettingsSection::Theme => rsx! { ThemeSettings {} },
                            SettingsSection::Display => rsx! { DisplaySettings {} },
                            SettingsSection::Privacy | SettingsSection::Storage => rsx! { LoadedSettings { key: "{section.slug()}", section } },
                            SettingsSection::Account => rsx! {
                                section { id: "login-security", class: "settings-card", aria_labelledby: "login-security-title",
                                    h3 { id: "login-security-title", {Message::AccountLoginSecurity.text()} }
                                    p { {Message::AccountLoginMethod.text()} }
                                    h4 { {Message::AccountLoginOtp.text()} }
                                    p { class: "section-description", {Message::AccountLoginOtpHint.text()} }
                                }
                                {rsx! { ChangePasswordForm { key: "{account.id}", username: account.username.clone() } }}
                                SessionSettings { account }
                            },
                        }
                    }
                }
            }
        } else {
            SignInPrompt {}
        }
    }
}

#[component]
fn SaveSettings(busy: bool, saved: bool) -> Element {
    rsx! {
        div { class: "settings-save",
            span { class: "save-success", role: "status",
                if saved { Check {} "저장했어요" }
            }
            button { class: "button button-primary", disabled: busy, r#type: "submit",
                if busy { "저장 중" } else { "변경사항 저장" }
            }
        }
    }
}

#[component]
fn ThemeSettings() -> Element {
    let mut state = use_context::<AppState>();
    let appearance = (state.appearance)();
    let mut theme = use_signal(|| appearance.theme);
    let mut accent = use_signal(|| {
        appearance
            .accent_color
            .clone()
            .unwrap_or_else(|| "#24786b".to_owned())
    });
    let mut custom_accent = use_signal(|| appearance.accent_color.is_some());
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card", oninput: move |_| saved.set(false), onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            let input = Appearance {
                theme: theme(),
                font_size: appearance.font_size,
                accent_color: custom_accent().then_some(accent()),
            };
            busy.set(true);
            saved.set(false);
            error.set(None);
            spawn_forever(async move {
                match api::update_appearance_settings(input).await {
                    Ok(updated) => {
                        state.appearance.set(updated);
                        if let Ok(mut saved) = saved.try_write() { *saved = true; }
                    }
                    Err(err) => {
                        if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                    }
                }
                if let Ok(mut busy) = busy.try_write() { *busy = false; }
            });
        },
            fieldset { class: "layout-preference", disabled: busy(),
                legend { Palette {} {Message::SettingsTheme.text()} }
                div { class: "layout-options",
                    label { class: if theme() == ColorTheme::Light { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "theme", checked: theme() == ColorTheme::Light,
                            onchange: move |_| { theme.set(ColorTheme::Light); saved.set(false); }
                        }
                        Sun {} strong { {Message::SettingsThemeLight.text()} } span { {Message::SettingsThemeLightHint.text()} }
                    }
                    label { class: if theme() == ColorTheme::Dark { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "theme", checked: theme() == ColorTheme::Dark,
                            onchange: move |_| { theme.set(ColorTheme::Dark); saved.set(false); }
                        }
                        Moon {} strong { {Message::SettingsThemeDark.text()} } span { {Message::SettingsThemeDarkHint.text()} }
                    }
                }
            }
            label { class: "theme-accent-toggle",
                input { r#type: "checkbox", checked: custom_accent(), disabled: busy(),
                    onchange: move |event| { custom_accent.set(event.checked()); saved.set(false); }
                }
                {Message::SettingsAccentCustom.text()}
            }
            div { class: "settings-field theme-accent-field",
                label { r#for: "accent-color", {Message::SettingsAccent.text()} }
                input { id: "accent-color", r#type: "color", value: "{accent}",
                    disabled: busy() || !custom_accent(),
                    oninput: move |event| { accent.set(event.value()); saved.set(false); }
                }
                button { r#type: "button", class: "text-button", disabled: busy() || !custom_accent(),
                    onclick: move |_| {
                        custom_accent.set(false);
                        accent.set("#24786b".to_owned());
                        saved.set(false);
                    },
                    {Message::SettingsAccentDefault.text()}
                }
            }
            p { class: "section-description", {Message::SettingsAccentHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: busy(), saved: saved() }
        }
    }
}

#[component]
fn FontSizeSettings() -> Element {
    let mut state = use_context::<AppState>();
    let appearance = (state.appearance)();
    let mut font_size = use_signal(|| appearance.font_size);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card", oninput: move |_| saved.set(false), onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            let input = Appearance {
                theme: appearance.theme,
                font_size: font_size(),
                accent_color: appearance.accent_color.clone(),
            };
            busy.set(true);
            saved.set(false);
            error.set(None);
            spawn_forever(async move {
                match api::update_appearance_settings(input).await {
                    Ok(updated) => {
                        state.appearance.set(updated);
                        if let Ok(mut saved) = saved.try_write() { *saved = true; }
                    }
                    Err(err) => {
                        if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                    }
                }
                if let Ok(mut busy) = busy.try_write() { *busy = false; }
            });
        },
            fieldset { class: "layout-preference", disabled: busy(),
                legend { Type {} {Message::SettingsFontSize.text()} }
                div { class: "layout-options font-size-options",
                    label { class: if font_size() == FontSize::VerySmall { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "font-size", checked: font_size() == FontSize::VerySmall,
                            onchange: move |_| { font_size.set(FontSize::VerySmall); saved.set(false); }
                        }
                        strong { {Message::SettingsFontSizeVerySmall.text()} } span { "87.5%" }
                    }
                    label { class: if font_size() == FontSize::Small { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "font-size", checked: font_size() == FontSize::Small,
                            onchange: move |_| { font_size.set(FontSize::Small); saved.set(false); }
                        }
                        strong { {Message::SettingsFontSizeSmall.text()} } span { "93.75%" }
                    }
                    label { class: if font_size() == FontSize::Normal { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "font-size", checked: font_size() == FontSize::Normal,
                            onchange: move |_| { font_size.set(FontSize::Normal); saved.set(false); }
                        }
                        strong { {Message::SettingsFontSizeNormal.text()} } span { "100%" }
                    }
                    label { class: if font_size() == FontSize::Large { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "font-size", checked: font_size() == FontSize::Large,
                            onchange: move |_| { font_size.set(FontSize::Large); saved.set(false); }
                        }
                        strong { {Message::SettingsFontSizeLarge.text()} } span { "106.25%" }
                    }
                    label { class: if font_size() == FontSize::VeryLarge { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "font-size", checked: font_size() == FontSize::VeryLarge,
                            onchange: move |_| { font_size.set(FontSize::VeryLarge); saved.set(false); }
                        }
                        strong { {Message::SettingsFontSizeVeryLarge.text()} } span { "112.5%" }
                    }
                }
            }
            p { class: "section-description", {Message::SettingsFontSizeHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: busy(), saved: saved() }
        }
    }
}

#[component]
fn DisplaySettings() -> Element {
    let mut state = use_context::<AppState>();
    let mut saving = state.mode_saving;
    let mut draft = use_signal(|| None::<DisplayMode>);
    let mut error = use_signal(|| None::<String>);
    let mut saved = use_signal(|| false);
    let mode = draft().unwrap_or_else(|| (state.mode)());
    rsx! {
        FontSizeSettings {}
        form { class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if saving() { return; }
            let Some(account) = (state.account)() else { return; };
            saving.set(true);
            saved.set(false);
            error.set(None);
            spawn_forever(async move {
                let result = api::update_display_settings(mode).await;
                saving.set(false);
                if !state.account.peek().as_ref().is_some_and(|current| current.id == account.id) {
                    return;
                }
                match result {
                    Ok(mode) => {
                        state.mode.set(mode);
                        if let Ok(mut draft) = draft.try_write() { *draft = None; }
                        if let Ok(mut saved) = saved.try_write() { *saved = true; }
                    }
                    Err(err) => {
                        if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                    }
                }
            });
        },
            fieldset { class: "layout-preference", disabled: saving(),
                legend { PanelsTopLeft {} "기본 화면" }
                div { class: "layout-options",
                    label { class: if mode == DisplayMode::Single { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "display-mode", checked: mode == DisplayMode::Single,
                            onchange: move |_| { draft.set(Some(DisplayMode::Single)); saved.set(false); }
                        }
                        PanelTop {} strong { "1칼럼" } span { "한 열에서 전환" }
                    }
                    label { class: if mode == DisplayMode::Deck { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "display-mode", checked: mode == DisplayMode::Deck,
                            onchange: move |_| { draft.set(Some(DisplayMode::Deck)); saved.set(false); }
                        }
                        Columns3 {} strong { "덱" } span { {Message::DeckModeHint.text()} }
                    }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: saving(), saved: saved() }
        }
    }
}

#[component]
fn LoadedSettings(section: SettingsSection) -> Element {
    let data = use_resource(api::settings);
    match data() {
        Some(Ok(settings)) => match section {
            SettingsSection::Privacy => {
                rsx! {
                    DefaultVisibilitySetting { initial: settings.default_visibility }
                    FollowApprovalSetting { initial_locked: settings.follow_locked }
                }
            }
            SettingsSection::Storage => rsx! { StorageSettings { settings } },
            _ => VNode::empty(),
        },
        Some(Err(error)) => rsx! { ErrorNotice { message: error.to_string() } },
        None => rsx! { Loading {} },
    }
}

#[component]
fn DefaultVisibilitySetting(initial: Option<Visibility>) -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut value = use_signal(|| initial);
    let choices = [
        (None, Message::SettingsDefaultVisibilityLast, Message::SettingsDefaultVisibilityLastHint),
        (Some(Visibility::Public), Message::SettingsDefaultVisibilityPublic, Message::SettingsDefaultVisibilityPublicHint),
        (Some(Visibility::Home), Message::SettingsDefaultVisibilityHome, Message::SettingsDefaultVisibilityHomeHint),
        (Some(Visibility::Followers), Message::SettingsDefaultVisibilityFollowers, Message::SettingsDefaultVisibilityFollowersHint),
        (Some(Visibility::Specified), Message::SettingsDefaultVisibilitySpecified, Message::SettingsDefaultVisibilitySpecifiedHint),
    ];
    rsx! {
        form { class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            let Some(account) = (state.account)() else { return; };
            let viewer_revision = (state.viewer_revision)();
            let choice = value();
            busy.set(true);
            saved.set(false);
            error.set(None);
            spawn_forever(async move {
                let result = api::update_default_visibility(choice).await;
                let same_viewer = (state.viewer_revision)() == viewer_revision
                    && state.account.peek().as_ref().is_some_and(|current| current.id == account.id);
                match result {
                    Ok(updated) if same_viewer && updated.account.id == account.id => {
                        state.set_default_visibility(updated.default_visibility);
                        if let Ok(mut saved) = saved.try_write() { *saved = true; }
                    }
                    Ok(_) => {}
                    Err(err) if same_viewer => {
                        if let Ok(mut error) = error.try_write() { *error = Some(err.to_string()); }
                    }
                    Err(_) => {}
                }
                if let Ok(mut busy) = busy.try_write() { *busy = false; }
            });
        },
            fieldset { class: "layout-preference", disabled: busy(),
                legend { Eye {} {Message::SettingsDefaultVisibility.text()} }
                div { class: "layout-options visibility-options",
                    for (choice, title, hint) in choices {
                        label {
                            key: "{title.text()}",
                            class: if value() == choice { "layout-option selected" } else { "layout-option" },
                            input { r#type: "radio", name: "default-visibility", checked: value() == choice,
                                onchange: move |_| { value.set(choice); saved.set(false); }
                            }
                            if let Some(scope) = choice { VisibilityIcon { value: scope } } else { RotateCcw {} }
                            strong { {title.text()} } span { {hint.text()} }
                        }
                    }
                }
            }
            p { class: "section-description", {Message::SettingsDefaultVisibilityHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: busy(), saved: saved() }
        }
    }
}

#[component]
fn StorageSettings(settings: UserSettings) -> Element {
    rsx! {
        div { class: "settings-card",
            dl { class: "storage-details",
                div { dt { "현재 사용량" } dd { "{bytes_label(settings.media_used_bytes)}" } }
                div { dt { "누적 용량 한도" } dd { if let Some(quota) = settings.media_quota_bytes { "{bytes_label(quota)}" } else { "제한 없음" } } }
                div { dt { "한 파일 크기" } dd { "{bytes_label(settings.max_upload_bytes as i64)}까지" } }
            }
            p { class: "section-description", "정지 이미지와 애니메이션, 동영상, 오디오를 한 글에 최대 4개까지 첨부할 수 있어요." }
        }
    }
}

#[component]
fn ChangePasswordForm(username: String) -> Element {
    let mut current_password = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut confirmation = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut mismatch = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let clear_feedback = use_callback(move |()| {
        saved.set(false);
        mismatch.set(false);
        error.set(None);
    });
    rsx! {
        form { class: "settings-card", method: "post", aria_labelledby: "change-password-title",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                clear_feedback.call(());
                let value = |name: &str| match event.get_first(name) {
                    Some(dioxus::html::FormValue::Text(value)) => value,
                    _ => String::new(),
                };
                let current = value("current-password");
                let new = value("new-password");
                let repeated = value("password-confirmation");
                current_password.set(current.clone());
                new_password.set(new.clone());
                confirmation.set(repeated.clone());
                if new != repeated {
                    mismatch.set(true);
                    return;
                }
                busy.set(true);
                spawn(async move {
                    match api::change_password(current, new).await {
                        Ok(()) => {
                            current_password.set(String::new());
                            new_password.set(String::new());
                            confirmation.set(String::new());
                            saved.set(true);
                        }
                        Err(err) => error.set(Some(err.to_string())),
                    }
                    busy.set(false);
                });
            },
            h3 { id: "change-password-title", {Message::ChangePassword.text()} }
            input { r#type: "text", name: "username", autocomplete: "username", value: "{username}", hidden: true, readonly: true }
            label { r#for: "current-password", {Message::ChangePasswordCurrent.text()} }
            input { id: "current-password", name: "current-password", r#type: "password", autocomplete: "current-password",
                required: true, readonly: busy(), value: "{current_password}",
                oninput: move |event| { current_password.set(event.value()); clear_feedback.call(()); }
            }
            label { r#for: "new-password", {Message::ChangePasswordNew.text()} }
            input { id: "new-password", name: "new-password", r#type: "password", autocomplete: "new-password",
                aria_describedby: "change-password-hint", required: true, minlength: 12, readonly: busy(), value: "{new_password}",
                oninput: move |event| { new_password.set(event.value()); clear_feedback.call(()); }
            }
            p { id: "change-password-hint", class: "section-description", {Message::SignupPasswordHint.text()} }
            label { r#for: "password-confirmation", {Message::ChangePasswordConfirmation.text()} }
            input { id: "password-confirmation", name: "password-confirmation", r#type: "password", autocomplete: "new-password",
                aria_invalid: mismatch(), aria_describedby: mismatch().then_some("change-password-mismatch"),
                required: true, readonly: busy(), value: "{confirmation}",
                oninput: move |event| { confirmation.set(event.value()); clear_feedback.call(()); }
            }
            if mismatch() {
                p { id: "change-password-mismatch", class: "error-notice", role: "alert", {Message::ChangePasswordMismatch.text()} }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            div { class: "settings-save",
                span { class: "save-success", role: "status",
                    if saved() { Check {} {Message::ChangePasswordSaved.text()} }
                }
                button { class: "button button-primary", disabled: busy(), r#type: "submit",
                    {if busy() { Message::ChangePasswordBusy } else { Message::ChangePassword }.text()}
                }
            }
        }
    }
}

#[component]
fn SessionSettings(account: Account) -> Element {
    let data = use_resource(api::settings);
    rsx! {
        div { class: "settings-card session-card",
            div { h3 { "로그인한 계정" } p { "@{account.username}" } }
            super::shared::LogoutButton {}
        }
        if data.read().as_ref().is_some_and(|result| result.as_ref().is_ok_and(|settings| settings.federation_enabled)) {
            RemoteProfileLookup {}
        }
    }
}

fn profile_image_url(account: &Account, slot: ProfileImage) -> Option<&str> {
    match slot {
        ProfileImage::Avatar => account.avatar_url.as_deref(),
        ProfileImage::Banner => account.banner_url.as_deref(),
    }
}

#[derive(Clone, PartialEq)]
struct ProfileImageSnapshot {
    viewer: u64,
    owner: String,
    slot: ProfileImage,
    url: Option<String>,
}

impl ProfileImageSnapshot {
    fn capture(viewer: u64, account: &Account, slot: ProfileImage) -> Self {
        Self { viewer, owner: account.id.clone(), slot, url: profile_image_url(account, slot).map(str::to_owned) }
    }

    fn is_current(&self, state: AppState, slot: ProfileImage) -> bool {
        self.slot == slot && self.viewer == *state.viewer_revision.peek()
            && state.account.peek().as_ref().is_some_and(|account| {
                account.host.is_none() && account.id == self.owner
                    && profile_image_url(account, self.slot) == self.url.as_deref()
            })
    }
}

#[derive(Clone)]
struct ProfileCrop {
    id: uuid::Uuid,
    snapshot: ProfileImageSnapshot,
    file: FileData,
    existing: bool,
}

#[component]
fn ProfileImageField(slot: ProfileImage) -> Element {
    let state = use_context::<AppState>();
    let mut status = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut input_version = use_signal(|| 0_u64);
    let mut error = use_signal(|| None::<String>);
    let mut pending = use_signal(|| None::<ProfileCrop>);

    let label = match slot {
        ProfileImage::Avatar => "프로필 사진",
        ProfileImage::Banner => "프로필 배너",
    };

    let target = match slot {
        ProfileImage::Avatar => CropTarget::Avatar,
        ProfileImage::Banner => CropTarget::Banner,
    };
    let viewer = (state.viewer_revision)();
    let current = state.account.read().as_ref().filter(|account| account.host.is_none())
        .map(|account| ProfileImageSnapshot::capture(viewer, account, slot));
    let image = current.as_ref().and_then(|s| s.url.as_deref());
    let crop_current = image.and_then(stored_image_id).is_some();

    let set = use_callback(move |(snapshot, file): (ProfileImageSnapshot, Option<FileData>)| {
        if *busy.peek() || !snapshot.is_current(state, slot) {
            return;
        }
        busy.set(true);
        error.set(None);
        status.set(false);

        spawn_forever(async move {
            let result = async {
                if !snapshot.is_current(state, slot) {
                    return Ok(None);
                }

                let id = match file {
                    Some(file) => Some(crate::media_api::upload_media(None, Some(snapshot.owner.clone()), file.into()).await?.id),
                    None => None,
                };
                if !snapshot.is_current(state, slot) {
                    return Ok(None);
                }
                api::set_profile_image(slot, id).await.map(Some)
            }
            .await;

            let current = snapshot.is_current(state, slot);
            match result {
                Ok(Some(updated)) if current && updated.id == snapshot.owner => {
                    if let Some(mut account) = (state.account)() {
                        match slot {
                            ProfileImage::Avatar => account.avatar_url = updated.avatar_url,
                            ProfileImage::Banner => account.banner_url = updated.banner_url,
                        }
                        state.set_account(Some(account));
                    }
                    if let Ok(mut status) = status.try_write() {
                        *status = true;
                    }
                }
                Err(e) if current => {
                    if let Ok(mut error) = error.try_write() {
                        *error = Some(format!("{label}을 변경할 수 없습니다. {e}"));
                    }
                }
                _ => {}
            }

            if let Ok(mut busy) = busy.try_write() {
                *busy = false;
            }
        });
    });

    let select = use_callback(move |(snapshot, file): (ProfileImageSnapshot, FileData)| {
        if *busy.peek() || pending.peek().is_some() || !snapshot.is_current(state, slot) {
            return;
        }
        input_version += 1;
        error.set(None);
        pending.set(Some(ProfileCrop { id: uuid::Uuid::new_v4(), snapshot, file, existing: false }));
    });
    let open_current = use_callback(move |snapshot: ProfileImageSnapshot| {
        if *busy.peek() || pending.peek().is_some() || !snapshot.is_current(state, slot) {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn(async move {
            let original = load_owned_image(snapshot.url.as_deref().unwrap_or_default(), (state.max_upload_bytes)()).await;
            busy.set(false);
            if !snapshot.is_current(state, slot) {
                return;
            }
            if let Some(file) = original {
                pending.set(Some(ProfileCrop { id: uuid::Uuid::new_v4(), snapshot, file, existing: true }));
            } else {
                error.set(Some(Message::CropOriginalFailed.text()));
            }
        });
    });
    use_effect(move || {
        let _ = (state.viewer_revision)();
        let _ = state.account.read();
        let stale = pending.read().as_ref().is_some_and(|crop| !crop.snapshot.is_current(state, slot));
        if stale {
            pending.set(None);
        }
    });
    let apply = use_callback(move |(id, file): (uuid::Uuid, FileData)| {
        let Some(crop) = pending.peek().as_ref().filter(|crop| crop.id == id).cloned() else {
            return;
        };
        pending.set(None);
        if !crop.existing || !same_file(&crop.file, &file) {
            set.call((crop.snapshot, Some(file)));
        }
    });
    let editor = pending().filter(|crop| Some(&crop.snapshot) == current.as_ref());
    let pick_slot = current.clone();
    let crop_slot = current.clone();
    let remove_slot = current.clone();
    let is_banner = slot == ProfileImage::Banner;
    let action = if busy() {
        "처리 중"
    } else if image.is_some() {
        "이미지 변경"
    } else {
        "이미지 선택"
    };
    rsx! {
        div { class: "profile-image-field",
            div { class: if is_banner { "profile-image-preview profile-banner-preview" } else { "profile-image-preview" },
                if let Some(src) = image {
                    img { src: "{src}", alt: "" }
                } else if is_banner {
                    Image {}
                } else {
                    UserRound {}
                }
            }
            div { class: "profile-image-actions",
                span { class: "profile-image-label", "{label}" }
                div {
                    label { class: "button button-small profile-image-picker",
                        "{action}"
                        input {
                            key: "{input_version}",
                            r#type: "file", aria_label: "{action} · {label}",
                            accept: "image/png,image/apng,image/jpeg,image/webp,image/gif",
                            disabled: busy() || pick_slot.is_none(),
                            onchange: move |e| {
                                if let (Some(snapshot), Some(file)) = (pick_slot.clone(), e.files().into_iter().next()) {
                                    select.call((snapshot, file));
                                }
                            }
                        }
                    }
                    if crop_current {
                        button { r#type: "button", class: "button button-small button-quiet",
                            aria_label: format!("{} · {label}", Message::ProfileCropCurrent.text()),
                            aria_haspopup: "dialog", disabled: busy(), onclick: move |_| {
                                if let Some(snapshot) = crop_slot.clone() {
                                    open_current.call(snapshot);
                                }
                            },
                            {Message::ProfileCropCurrent.text()}
                        }
                    }
                    if image.is_some() {
                        button { r#type: "button", class: "button button-small button-quiet profile-image-remove",
                            aria_label: "{label} 제거", disabled: busy(), onclick: move |_| {
                                if let Some(snapshot) = remove_slot.clone() {
                                    set.call((snapshot, None));
                                }
                            }, "제거"
                        }
                    }
                }
            }
            span { class: "save-success profile-image-status", role: "status",
                if status() { Check {} "저장했어요" }
            }
            if let Some(message) = error() { ErrorNotice { message } }
        }
        if let Some(crop) = editor {
            CropEditor {
                key: "{crop.id}", file: crop.file, target, max_bytes: (state.max_upload_bytes)(),
                on_apply: move |file| apply.call((crop.id, file)),
                on_cancel: move |_| {
                    if pending.peek().as_ref().is_some_and(|active| active.id == crop.id) {
                        pending.set(None);
                    }
                },
            }
        }
    }
}

#[component]
fn FollowApprovalSetting(initial_locked: bool) -> Element {
    let mut state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut value = use_signal(|| initial_locked);
    let locked = value();
    rsx! {
        section { class: "settings-card",
            div { class: "follow-approval-heading",
                h3 { UserRound {} "팔로우 승인" }
                button { class: "button button-small follow-approval-switch", r#type: "button", role: "switch", aria_label: "팔로우 승인", aria_checked: locked, aria_describedby: "follow-approval-description", disabled: busy(),
                    onclick: move |_| {
                        busy.set(true);
                        error.set(None);
                        spawn(async move {
                            match api::set_follow_locked(!locked).await {
                                Ok(locked) => {
                                    value.set(locked);
                                    state.follow_locked.set(locked);
                                }
                                Err(err) => error.set(Some(err.to_string())),
                            }
                            busy.set(false);
                        });
                    }, if locked { "승인 필요" } else { "자동 승인" }
                }
            }
            p { id: "follow-approval-description", class: "section-description", "켜면 새 팔로우 신청을 직접 승인합니다. 받은 신청은 알림에서 확인하세요." }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}
