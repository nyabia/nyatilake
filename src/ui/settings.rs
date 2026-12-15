mod appearance;
mod authenticator;
mod email;
mod profile;
mod withdraw;

use self::appearance::{FontSizeSettings, ThemeSettings};
use super::{
    composer::publishing::{PublicationOrigin, TransferStatus},
    i18n::Message,
    image_crop::{CropEditor, CropTarget},
    image_crop_source::{load_owned_image, same_file, stored_image_id},
    note_navigation::{settings_has_app_origin, Column},
    pages::timeline::ColumnIcon,
    search::RemoteProfileLookup,
    shared::*,
    AppState, Route,
};
use crate::{
    api,
    models::{
        account::{Account, ProfileImage},
        feed::FeedKind,
        note::Visibility,
        preferences::{Appearance, AppearanceFields, DisplayMode},
    },
};
use dioxus::{
    core::spawn_forever,
    html::FileData,
    prelude::*,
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

    fn title(self) -> String {
        match self {
            Self::Profile => Message::SettingsSectionProfile,
            Self::Theme => Message::SettingsTheme,
            Self::Display => Message::SettingsSectionDisplay,
            Self::Privacy => Message::SettingsSectionPrivacy,
            Self::Storage => Message::SettingsSectionStorage,
            Self::Account => Message::SettingsSectionAccount,
        }
        .text()
    }

    fn icon(self) -> Element {
        match self {
            Self::Profile => rsx! { UserRound {} },
            Self::Theme => rsx! { Palette {} },
            Self::Display => rsx! { PanelsTopLeft {} },
            Self::Privacy => rsx! { Eye {} },
            Self::Storage => rsx! { Archive {} },
            Self::Account => rsx! { KeyRound {} },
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
pub(super) fn SettingsScreen(section: SettingsSection, mobile: bool) -> Element {
    let account = (use_context::<AppState>().account)();
    let title = section.title();
    let heading = Message::SettingsHeading.text();
    rsx! {
        div { class: "settings-screen",
            if mobile { MobileSettingsHeader { section, show_sections: account.is_some() } }
            TransferStatus { origin: PublicationOrigin::Page(Route::Settings { section }) }
            if let Some(account) = account {
                div { class: "settings-grid",
                    if !mobile {
                        SettingsNavigation { title: heading, SettingsLinks { section } }
                    }
                    section { class: "settings-panel", aria_labelledby: "settings-section-title",
                        h2 { id: "settings-section-title", "{title}" }
                        match section {
                            SettingsSection::Profile => rsx! { profile::ProfileSettings { key: "{account.id}" } },
                            SettingsSection::Theme => rsx! {
                                ThemeSettings { key: "{account.id}", account_id: account.id.clone() }
                            },
                            SettingsSection::Display => rsx! {
                                DisplaySettings { key: "{account.id}", account_id: account.id.clone() }
                                {rsx! { MobilePrimaryFeedSettings { key: "{account.id}", account_id: account.id } }}
                            },
                            SettingsSection::Privacy => rsx! { PrivacySettings { key: "{account.id}", account_id: account.id } },
                            SettingsSection::Storage => rsx! { StorageSettings { key: "{account.id}", account_id: account.id } },
                            SettingsSection::Account => rsx! {
                                section { id: "login-security", class: "settings-card", aria_labelledby: "login-security-title",
                                    h3 { id: "login-security-title", {Message::AccountLoginSecurity.text()} }
                                    p { {Message::AccountLoginMethod.text()} }
                                    {rsx! { authenticator::AuthenticatorSettings { key: "{account.id}" } }}
                                }
                                {rsx! { ChangePasswordForm { key: "{account.id}", username: account.username.clone() } }}
                                {rsx! { email::RecoveryEmailSettings { key: "{account.id}", account_id: account.id.clone() } }}
                                {rsx! { withdraw::WithdrawSettings { key: "{account.id}", username: account.username.clone() } }}
                                SessionSettings { account }
                            },
                        }
                    }
                }
            } else {
                SignInPrompt {}
            }
        }
    }
}

#[component]
fn SettingsLinks(section: SettingsSection, #[props(default)] in_menu: bool) -> Element {
    rsx! {
        for item in SettingsSection::ALL {
            {
                let selected = item == section;
                rsx! {
                    SettingsNavigationLink {
                        key: "{item.slug()}", to: Route::Settings { section: item }, label: item.title(), selected,
                        on_navigate: in_menu.then(|| EventHandler::new(move |_| sync_settings_navigation(true, selected))),
                        {item.icon()}
                    }
                }
            }
        }
    }
}

#[component]
fn MobileSettingsHeader(section: SettingsSection, show_sections: bool) -> Element {
    let nav = navigator();
    let from_app = settings_has_app_origin();
    rsx! {
        div { class: "settings-mobile-chrome",
            header { class: "settings-mobile-header",
                button { class: "button button-quiet", r#type: "button", onclick: move |_| {
                    if from_app && nav.can_go_back() { nav.go_back(); }
                    else { nav.replace(Route::Timeline {}); }
                },
                    span { aria_hidden: "true", ArrowLeft {} }
                    {Message::SettingsBack.text()}
                }
                h1 { {Message::SettingsHeading.text()} }
            }
            if show_sections { MobileSettingsSections { section } }
        }
    }
}

const MOBILE_SETTINGS_MENU: &str = "settings-mobile-menu";

#[component]
fn MobileSettingsSections(section: SettingsSection) -> Element {
    let mut open = use_signal(|| false);
    use_effect(use_reactive((&section,), move |_| {
        sync_settings_navigation(false, true)
    }));
    let label = Message::SettingsSections.text();
    rsx! {
        div { class: "settings-mobile-navigation",
            nav { class: "settings-mobile-strip", aria_label: &label, SettingsLinks { section } }
            button { class: "icon-button settings-mobile-menu-trigger", r#type: "button",
                aria_label: &label, title: &label, aria_expanded: open(), aria_controls: MOBILE_SETTINGS_MENU,
                "popovertarget": MOBILE_SETTINGS_MENU, Menu {}
            }
            nav { class: "settings-mobile-menu", id: MOBILE_SETTINGS_MENU, popover: "auto", aria_label: label,
                onmounted: move |_| mount_settings_menu(),
                ontoggle: move |event| open.set(popover_open(event)),
                button { class: "button button-small", r#type: "button", autofocus: true,
                    "popovertarget": MOBILE_SETTINGS_MENU, "popovertargetaction": "hide",
                    X {} span { {Message::SettingsClose.text()} }
                }
                div { class: "settings-nav-links", SettingsLinks { section, in_menu: true } }
            }
        }
    }
}

fn mount_settings_menu() {
    let eval = document::eval(
        r#"
        const menu = document.getElementById(await dioxus.recv());
        menu?.addEventListener('beforetoggle', event => {
            if (event.newState !== 'open') return;
            const edge = menu.closest('.settings-mobile-chrome').getBoundingClientRect().bottom;
            menu.style.setProperty('--settings-menu-edge', `${edge + 4}px`);
        });
    "#,
    );
    let _ = eval.send(MOBILE_SETTINGS_MENU);
}

fn sync_settings_navigation(close_menu: bool, reveal: bool) {
    let eval = document::eval(
        r#"
        const [id, close, reveal] = await dioxus.recv();
        if (close) {
            const menu = document.getElementById(id);
            if (menu?.matches(':popover-open')) menu.hidePopover();
        }
        if (!reveal) return;
        await new Promise(requestAnimationFrame);
        const strip = document.querySelector('.settings-mobile-strip');
        const selected = strip?.querySelector('[aria-current=page]');
        if (!selected) return;
        const item = selected.getBoundingClientRect(), frame = strip.getBoundingClientRect();
        const delta = item.left < frame.left ? item.left - frame.left : Math.max(0, item.right - frame.right);
        if (delta) strip.scrollBy({left: delta, behavior: 'instant'});
    "#,
    );
    let _ = eval.send((MOBILE_SETTINGS_MENU, close_menu, reveal));
}

#[component]
fn SaveSettings(busy: bool, saved: bool, #[props(default)] unchanged: bool) -> Element {
    rsx! {
        div { class: "settings-save",
            span { class: "save-success", role: "status",
                if saved { Check {} {Message::SettingsSaved.text()} }
            }
            button { class: "button button-primary", disabled: busy || unchanged, r#type: "submit",
                {if busy { Message::SettingsSaving } else { Message::SettingsSave }.text()}
            }
        }
    }
}

fn save_feedback<T: 'static, V>(
    mut draft: Signal<Option<T>>,
    mut saved: Signal<bool>,
    mut error: Signal<Option<String>>,
    apply: impl FnOnce(V) + 'static,
) -> impl FnOnce(Result<V, ServerFnError>) {
    saved.set(false);
    error.set(None);
    move |result| match result {
        Ok(value) => {
            // The account outlives the form when the user navigates away while saving.
            apply(value);
            if let Ok(mut draft) = draft.try_write() {
                *draft = None;
            }
            if let Ok(mut saved) = saved.try_write() {
                *saved = true;
            }
        }
        Err(err) => {
            if let Ok(mut error) = error.try_write() {
                *error = Some(request_error_message(&err, Message::SettingsSaveFailed));
            }
        }
    }
}

fn save_appearance<T: 'static>(
    mut state: AppState,
    account_id: &str,
    input: Appearance,
    fields: AppearanceFields,
    draft: Signal<Option<T>>,
    saved: Signal<bool>,
    error: Signal<Option<String>>,
) {
    state.appearance_write.save(
        api::settings::update_appearance_settings(input, Some(fields), Some(account_id.to_owned())),
        save_feedback(draft, saved, error, move |updated| {
            state.appearance.set(updated)
        }),
    );
}

#[component]
fn DisplaySettings(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let saving = state.mode_write.pending();
    let mut draft = use_signal(|| None::<DisplayMode>);
    let mut error = use_signal(|| None::<String>);
    let mut saved = use_signal(|| false);
    let stored = (state.mode)();
    let mode = draft().unwrap_or(stored);
    rsx! {
        FontSizeSettings { account_id }
        form { id: "display-mode-settings", class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            state.save_display_mode(mode, save_feedback(draft, saved, error, |()| {}));
        },
            fieldset { class: "layout-preference", disabled: saving,
                legend { PanelsTopLeft {} "기본 화면" }
                div { class: "layout-options",
                    label { class: if mode == DisplayMode::Single { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "display-mode", checked: mode == DisplayMode::Single,
                            onchange: move |_| { draft.set((stored != DisplayMode::Single).then_some(DisplayMode::Single)); saved.set(false); error.set(None); }
                        }
                        PanelTop {} strong { "1칼럼" } span { "한 열에서 전환" }
                    }
                    label { class: if mode == DisplayMode::Deck { "layout-option selected" } else { "layout-option" },
                        input { r#type: "radio", name: "display-mode", checked: mode == DisplayMode::Deck,
                            onchange: move |_| { draft.set((stored != DisplayMode::Deck).then_some(DisplayMode::Deck)); saved.set(false); error.set(None); }
                        }
                        Columns3 {} strong { "덱" } span { {Message::DeckModeHint.text()} }
                    }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy: saving, saved: saved(), unchanged: mode == stored }
        }
    }
}

#[component]
fn MobilePrimaryFeedSettings(account_id: String) -> Element {
    let mut state = use_context::<AppState>();
    let busy = state.mobile_primary_feed_write.pending();
    let mut draft = use_signal(|| None::<FeedKind>);
    let mut error = use_signal(|| None::<String>);
    let mut saved = use_signal(|| false);
    let stored = (state.mobile_primary_feed)();
    let selected = draft().unwrap_or(stored);
    let choices = [
        (FeedKind::Home, Column::Home),
        (FeedKind::Local, Column::Local),
        (FeedKind::Social, Column::Social),
        (FeedKind::Global, Column::Global),
    ];

    rsx! {
        form { id: "mobile-primary-feed-settings", class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if selected == *state.mobile_primary_feed.peek() { return; }
            state.mobile_primary_feed_write.save(
                api::settings::update_mobile_primary_feed(selected, Some(account_id.clone())),
                save_feedback(draft, saved, error, move |feed| state.mobile_primary_feed.set(feed)),
            );
        },
            fieldset { class: "layout-preference", disabled: busy, aria_describedby: "mobile-primary-feed-hint",
                legend { Smartphone {} {Message::SettingsMobilePrimaryFeed.text()} }
                div { class: "layout-options",
                    for (feed, column) in choices {
                        label {
                            key: "{column.key()}",
                            class: if selected == feed { "layout-option selected" } else { "layout-option" },
                            input { r#type: "radio", name: "mobile-primary-feed", value: column.key(), checked: selected == feed,
                                onchange: move |_| { draft.set((stored != feed).then_some(feed)); saved.set(false); error.set(None); }
                            }
                            ColumnIcon { column }
                            strong { {column.label()} }
                        }
                    }
                }
            }
            p { id: "mobile-primary-feed-hint", class: "section-description", {Message::SettingsMobilePrimaryFeedHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy, saved: saved(), unchanged: selected == stored }
        }
    }
}

#[component]
fn SettingsLoadError(message: String, retry: EventHandler<()>) -> Element {
    rsx! {
        ErrorNotice { message }
        button { r#type: "button", class: "button button-small", onclick: move |_| retry.call(()),
            {Message::SettingsRetry.text()}
        }
    }
}

#[component]
fn PrivacySettings(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let owner = account_id.clone();
    let mut data = use_resource(move || {
        let owner = owner.clone();
        let epochs = state.settings_epochs();
        async move {
            let settings = api::settings::preferences().await?;
            if settings.account.id != owner
                || state.account.peek().as_ref().is_none_or(|a| a.id != owner)
            {
                return Ok(false);
            }
            state.apply_privacy(&settings, &epochs);
            Ok::<_, ServerFnError>(true)
        }
    });
    let result = data.read();
    match result.as_ref() {
        Some(Ok(true)) => rsx! {
            DefaultVisibilitySetting { account_id: account_id.clone() }
            FollowApprovalSetting { account_id }
        },
        Some(Ok(false)) => rsx! { ErrorNotice { message: Message::SettingsAccountChanged.text() } },
        Some(Err(error)) => {
            rsx! { SettingsLoadError {
                message: request_error_message(error, Message::SettingsLoadFailed),
                retry: move |_| data.restart(),
            } }
        }
        None => rsx! { Loading {} },
    }
}

#[component]
fn DefaultVisibilitySetting(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let busy = state.default_visibility_write.pending();
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let stored = (state.default_visibility)();
    let mut draft = use_signal(|| None::<Option<Visibility>>);
    let selected = draft().unwrap_or(stored);
    let choices = [
        (
            None,
            Message::SettingsDefaultVisibilityLast,
            Message::SettingsDefaultVisibilityLastHint,
        ),
        (
            Some(Visibility::Public),
            Message::SettingsDefaultVisibilityPublic,
            Message::SettingsDefaultVisibilityPublicHint,
        ),
        (
            Some(Visibility::Home),
            Message::SettingsDefaultVisibilityHome,
            Message::SettingsDefaultVisibilityHomeHint,
        ),
        (
            Some(Visibility::Followers),
            Message::SettingsDefaultVisibilityFollowers,
            Message::SettingsDefaultVisibilityFollowersHint,
        ),
        (
            Some(Visibility::Specified),
            Message::SettingsDefaultVisibilitySpecified,
            Message::SettingsDefaultVisibilitySpecifiedHint,
        ),
    ];
    rsx! {
        form { id: "default-visibility-settings", class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if selected == *state.default_visibility.peek() { return; }
            state.default_visibility_write.save(
                api::settings::update_default_visibility(selected, Some(account_id.clone())),
                save_feedback(draft, saved, error, move |updated: crate::models::preferences::UserSettings| {
                    state.set_default_visibility(updated.viewer.default_visibility);
                }),
            );
        },
            fieldset { class: "layout-preference", disabled: busy,
                legend { Eye {} {Message::SettingsDefaultVisibility.text()} }
                div { class: "layout-options visibility-options",
                    for (choice, title, hint) in choices {
                        label {
                            key: "{title.text()}",
                            class: if selected == choice { "layout-option selected" } else { "layout-option" },
                            input { r#type: "radio", name: "default-visibility", checked: selected == choice,
                                onchange: move |_| { draft.set((stored != choice).then_some(choice)); saved.set(false); error.set(None); }
                            }
                            if let Some(scope) = choice { VisibilityIcon { value: scope } } else { RotateCcw {} }
                            strong { {title.text()} } span { {hint.text()} }
                        }
                    }
                }
            }
            p { class: "section-description", {Message::SettingsDefaultVisibilityHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy, saved: saved(), unchanged: selected == stored }
        }
    }
}

#[component]
fn StorageSettings(account_id: String) -> Element {
    let mut data = use_resource(api::settings::settings);
    let result = data.read();
    let settings = match result.as_ref() {
        None => return rsx! { Loading {} },
        Some(Err(err)) => {
            return rsx! { SettingsLoadError {
                message: request_error_message(err, Message::SettingsLoadFailed),
                retry: move |_| data.restart(),
            } }
        }
        Some(Ok(settings)) if settings.viewer.account.id == account_id => settings,
        Some(Ok(_)) => {
            return rsx! { ErrorNotice { message: Message::SettingsAccountChanged.text() } }
        }
    };
    let used = settings.media_used_bytes;
    let quota = settings.media_quota_bytes;
    let pending = data.pending();
    rsx! {
        section { class: "settings-card storage-usage", aria_busy: pending,
            div { class: "storage-usage-heading",
                h3 { {Message::SettingsUsage.text()} }
                button { class: "button button-small button-quiet", r#type: "button", disabled: pending,
                    onclick: move |_| data.restart(),
                    RefreshCw {} {Message::SettingsRefresh.text()}
                }
            }
            if let Some(limit) = quota {
                if limit > 0 {
                    meter { min: "0", max: "{limit}", value: "{used.min(limit)}",
                        aria_label: Message::SettingsUsage.text(),
                    }
                }
                if used >= limit {
                    p { class: "storage-full", role: "status", {Message::SettingsStorageFull.text()} }
                }
            }
            dl { class: "storage-details",
                div { dt { {Message::SettingsUsed.text()} } dd { "{bytes_label(used)}" } }
                div { dt { {Message::SettingsQuota.text()} } dd {
                    if let Some(limit) = quota { "{bytes_label(limit)}" } else { {Message::SettingsUnlimited.text()} }
                } }
                if let Some(limit) = quota {
                    div { dt { {Message::SettingsRemaining.text()} } dd { "{bytes_label((limit - used).max(0))}" } }
                }
                div { dt { {Message::SettingsUploadLimit.text()} } dd { "{bytes_label(settings.viewer.max_upload_bytes as i64)}" } }
            }
            p { class: "section-description", {super::i18n::storage_attachment_limit()} }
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
                let current = form_value(&event, "current-password");
                let new = form_value(&event, "new-password");
                let repeated = form_value(&event, "password-confirmation");
                current_password.set(current.clone());
                new_password.set(new.clone());
                confirmation.set(repeated.clone());
                if new != repeated {
                    mismatch.set(true);
                    return;
                }
                busy.set(true);
                spawn(async move {
                    match api::auth::change_password(current, new).await {
                        Ok(()) => {
                            current_password.set(String::new());
                            new_password.set(String::new());
                            confirmation.set(String::new());
                            saved.set(true);
                        }
                        Err(err) => error.set(Some(request_error_message(&err, Message::SettingsSaveFailed))),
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
    let state = use_context::<AppState>();
    rsx! {
        div { class: "settings-card session-card",
            div { h3 { "로그인한 계정" } p { "@{account.username}" } }
            super::shared::LogoutButton {}
        }
        if (state.federation_enabled)() {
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
        Self {
            viewer,
            owner: account.id.clone(),
            slot,
            url: profile_image_url(account, slot).map(str::to_owned),
        }
    }

    fn is_current(&self, state: AppState, slot: ProfileImage) -> bool {
        self.slot == slot
            && self.viewer == *state.viewer_revision.peek()
            && state.account.peek().as_ref().is_some_and(|account| {
                account.host.is_none()
                    && account.id == self.owner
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
    let account = state.account.read();
    let account = account.as_ref().filter(|account| account.host.is_none());
    let current = account.map(|account| ProfileImageSnapshot::capture(viewer, account, slot));
    let image = current.as_ref().and_then(|s| s.url.as_deref());
    let crop_current = image.and_then(stored_image_id).is_some();

    let set = use_callback(
        move |(snapshot, file): (ProfileImageSnapshot, Option<FileData>)| {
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
                        Some(file) => Some(
                            crate::media_api::upload_media(
                                None,
                                Some(snapshot.owner.clone()),
                                file.into(),
                            )
                            .await?
                            .id,
                        ),
                        None => None,
                    };
                    if !snapshot.is_current(state, slot) {
                        return Ok(None);
                    }
                    api::profile::set_profile_image(slot, id).await.map(Some)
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
        },
    );

    let select = use_callback(move |(snapshot, file): (ProfileImageSnapshot, FileData)| {
        if *busy.peek() || pending.peek().is_some() || !snapshot.is_current(state, slot) {
            return;
        }
        input_version += 1;
        error.set(None);
        pending.set(Some(ProfileCrop {
            id: uuid::Uuid::new_v4(),
            snapshot,
            file,
            existing: false,
        }));
    });
    let open_current = use_callback(move |snapshot: ProfileImageSnapshot| {
        if *busy.peek() || pending.peek().is_some() || !snapshot.is_current(state, slot) {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn(async move {
            let original = load_owned_image(
                snapshot.url.as_deref().unwrap_or_default(),
                (state.max_upload_bytes)(),
            )
            .await;
            busy.set(false);
            if !snapshot.is_current(state, slot) {
                return;
            }
            if let Some(file) = original {
                pending.set(Some(ProfileCrop {
                    id: uuid::Uuid::new_v4(),
                    snapshot,
                    file,
                    existing: true,
                }));
            } else {
                error.set(Some(Message::CropOriginalFailed.text()));
            }
        });
    });
    use_effect(move || {
        let _ = (state.viewer_revision)();
        let _ = state.account.read();
        let stale = pending
            .read()
            .as_ref()
            .is_some_and(|crop| !crop.snapshot.is_current(state, slot));
        if stale {
            pending.set(None);
        }
    });
    let apply = use_callback(move |(id, file): (uuid::Uuid, FileData)| {
        let Some(crop) = pending
            .peek()
            .as_ref()
            .filter(|crop| crop.id == id)
            .cloned()
        else {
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
                if is_banner {
                    if let Some(src) = image { img { src: "{src}", alt: "" } } else { Image {} }
                } else if let Some(account) = account {
                    Avatar { account: account.clone() }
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
fn FollowApprovalSetting(account_id: String) -> Element {
    let mut state = use_context::<AppState>();
    let busy = state.follow_locked_write.pending();
    let mut error = use_signal(|| None::<String>);
    let locked = (state.follow_locked)();
    rsx! {
        section { class: "settings-card",
            div { class: "follow-approval-heading",
                h3 { UserRound {} "팔로우 승인" }
                button { class: "button button-small follow-approval-switch", r#type: "button", role: "switch", aria_label: "팔로우 승인", aria_checked: locked, aria_describedby: "follow-approval-description", disabled: busy,
                    onclick: move |_| {
                        error.set(None);
                        state.follow_locked_write.save(
                            api::relationships::set_follow_locked(!locked, Some(account_id.clone())),
                            move |result| match result {
                                Ok(locked) => state.follow_locked.set(locked),
                                Err(err) => {
                                    if let Ok(mut error) = error.try_write() {
                                        *error = Some(request_error_message(&err, Message::SettingsSaveFailed));
                                    }
                                }
                            },
                        );
                    }, if locked { "승인 필요" } else { "자동 승인" }
                }
            }
            p { id: "follow-approval-description", class: "section-description", "켜면 새 팔로우 신청을 직접 승인합니다. 받은 신청은 알림에서 확인하세요." }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}
