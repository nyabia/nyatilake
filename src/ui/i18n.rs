use fluent_bundle::{concurrent::FluentBundle, FluentArgs, FluentResource};
use std::sync::LazyLock;

static KOREAN: LazyLock<FluentBundle<FluentResource>> = LazyLock::new(|| {
    let resource = FluentResource::try_new(include_str!("../../locales/ko.ftl").to_owned())
        .unwrap_or_else(|(_, errors)| panic!("Invalid locales/ko.ftl: {errors:?}"));
    let mut bundle = FluentBundle::new_concurrent(vec!["ko".parse().expect("valid locale")]);
    bundle
        .add_resource(resource)
        .expect("duplicate keys in locales/ko.ftl");
    bundle
});

macro_rules! messages {
    ($($(#[$attr:meta])* $name:ident => $key:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(super) enum Message {
            $($(#[$attr])* $name),+
        }

        impl Message {
            pub(super) fn text(self) -> String {
                let key = match self {
                    $($(#[$attr])* Self::$name => $key),+
                };
                format_message(key, None)
            }
        }

        #[cfg(test)]
        #[test]
        fn korean_messages_format() {
            $($(#[$attr])* assert!(!Message::$name.text().is_empty());)+
        }
    };
}

messages! {
    AdminHeading => "admin-heading",
    AdminRestricted => "admin-restricted",
    AdminGeneral => "admin-general",
    AdminSoftwareUrl => "admin-software-url",
    AdminSoftwareUrlHint => "admin-software-url-hint",
    AdminPolicies => "admin-policies",
    AdminStorage => "admin-storage",
    AdminMembers => "admin-members",
    AdminInvitations => "admin-invitations",
    AdminMonitoring => "admin-monitoring",
    AdminExtensions => "admin-extensions",
    ExtensionInstallHint => "extension-install-hint",
    ExtensionsEmpty => "extensions-empty",
    ExtensionState => "extension-state",
    ExtensionActive => "extension-active",
    ExtensionInactive => "extension-inactive",
    ExtensionCapabilities => "extension-capabilities",
    ExtensionDisable => "extension-disable",
    ExtensionEnable => "extension-enable",
    PublicProfileFields => "profile-public-extension-fields",
    ProfileReload => "profile-reload",
    ProfileUnsetField => "profile-unset-field",
    DeckOrder => "deck-order",
    DeckEarlier => "deck-earlier",
    DeckLater => "deck-later",
    QueueRefresh => "queue-refresh",
    QueuePending => "queue-pending",
    QueueRetrying => "queue-retrying",
    QueueLeased => "queue-leased",
    QueueFailed => "queue-failed",
    QueueCancelled => "queue-cancelled",
    QueueOutbox => "queue-outbox",
    QueueRetained => "queue-retained",
    QueueUndelivered => "queue-undelivered",
    QueueUnconfirmed => "queue-unconfirmed",
    QueueRedelivered => "queue-redelivered",
    QueueWaiting => "queue-waiting",
    QueueUnavailable => "queue-unavailable",
    QueueRecovery => "queue-recovery",
    AdminMembershipPageNavigation => "admin-membership-page-navigation",
    AdminMembershipPrevious => "admin-membership-previous",
    AdminMembershipNext => "admin-membership-next",
    AdminMembershipRetry => "admin-membership-retry",
    AdminMembersEmpty => "admin-members-empty",
    AdminMemberAdmin => "admin-member-admin",
    AdminMemberBot => "admin-member-bot",
    AdminMemberSuspended => "admin-member-suspended",
    AdminInvitationHint => "admin-invitation-hint",
    AdminInvitationLimit => "admin-invitation-limit",
    AdminInvitationInvalidLimit => "admin-invitation-invalid-limit",
    AdminInvitationCreate => "admin-invitation-create",
    AdminInvitationCreatedHint => "admin-invitation-created-hint",
    AdminInvitationCopy => "admin-invitation-copy",
    AdminInvitationList => "admin-invitation-list",
    AdminInvitationListEmpty => "admin-invitation-list-empty",
    AdminInvitationRevoked => "admin-invitation-revoked",
    AdminInvitationExhausted => "admin-invitation-exhausted",
    AdminInvitationRevoke => "admin-invitation-revoke",
    NoteActionBookmark => "note-action-bookmark",
    NoteActionUnbookmark => "note-action-unbookmark",
    NoteActionMore => "note-action-more",
    NoteActionCopy => "note-action-copy",
    NoteActionRedraft => "note-action-redraft",
    NoteActionCopied => "note-action-copied",
    NoteActionSelect => "note-action-select",
    NoteActionThread => "note-action-thread",
    NoteActionRemove => "note-action-remove",
    NoteEditHistory => "note-edit-history",
    NoteRevisions => "note-revisions",
    RevisionBack => "revision-back",
    RevisionLatest => "revision-latest",
    RevisionOlder => "revision-older",
    RevisionCw => "revision-cw",
    RevisionBody => "revision-body",
    RevisionHint => "revision-hint",
    RevisionSave => "revision-save",
    NoteRenoted => "note-renoted",
    NoteRenoteUnavailable => "note-renote-unavailable",
    NoteTimeNow => "note-time-now",
    YoutubeEmbedPlay => "youtube-embed-play",
    YoutubeEmbedTitle => "youtube-embed-title",
    YoutubeEmbedLoadHint => "youtube-embed-load-hint",
    Bookmarks => "bookmarks",
    BookmarksEmpty => "bookmarks-empty",
    BookmarksHint => "bookmarks-hint",
    BookmarksPrevious => "bookmarks-previous",
    BookmarksNext => "bookmarks-next",
    BookmarksRetry => "bookmarks-retry",
    Login => "login",
    Signup => "signup",
    InitialSetup => "initial-setup",
    InitialSetupHint => "initial-setup-hint",
    SignupBusy => "signup-busy",
    SignupClosed => "signup-closed",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SignupInvitationUnavailable => "signup-invitation-unavailable",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SignupInvitationCheckFailed => "signup-invitation-check-failed",
    SignupPasswordHint => "signup-password-hint",
    OpenRegistration => "open-registration",
    LoginUsername => "login-username",
    LoginPassword => "login-password",
    LoginOtpToggle => "login-otp-toggle",
    LoginOtpLabel => "login-otp-label",
    LoginOtpPlaceholder => "login-otp-placeholder",
    LoginSubmitting => "login-submitting",
    ChangePassword => "change-password",
    ChangePasswordCurrent => "change-password-current",
    ChangePasswordNew => "change-password-new",
    ChangePasswordConfirmation => "change-password-confirmation",
    ChangePasswordMismatch => "change-password-mismatch",
    ChangePasswordBusy => "change-password-busy",
    ChangePasswordSaved => "change-password-saved",
    LandingAttribution => "landing-attribution",
    LandingProductIntro => "landing-product-intro",
    LandingSiteError => "landing-site-error",
    OpenApp => "open-app",
    PublicNavigation => "public-navigation",
    ServerHomeLink => "server-home-link",
    PublicPreviewTitle => "public-preview-title",
    PublicPreviewLoading => "public-preview-loading",
    PublicPreviewEmpty => "public-preview-empty",
    PublicPreviewError => "public-preview-error",
    PublicPreviewRetry => "public-preview-retry",
    PublicTimelineLink => "public-timeline-link",
    EmojiCatalog => "emoji-catalog",
    EmojiPicker => "emoji-picker",
    EmojiPickerSearchLabel => "emoji-picker-search-label",
    EmojiPickerSearchPlaceholder => "emoji-picker-search-placeholder",
    EmojiRecent => "emoji-recent",
    EmojiPins => "emoji-pins",
    EmojiPinEdit => "emoji-pin-edit",
    EmojiPinHint => "emoji-pin-hint",
    EmojiUnicode => "emoji-unicode",
    EmojiCustom => "emoji-custom",
    EmojiCustomEmpty => "emoji-custom-empty",
    EmojiGroupSmileys => "emoji-group-smileys",
    EmojiGroupPeople => "emoji-group-people",
    EmojiGroupAnimals => "emoji-group-animals",
    EmojiGroupFood => "emoji-group-food",
    EmojiGroupTravel => "emoji-group-travel",
    EmojiGroupActivities => "emoji-group-activities",
    EmojiGroupObjects => "emoji-group-objects",
    EmojiGroupSymbols => "emoji-group-symbols",
    EmojiGroupFlags => "emoji-group-flags",
    EmojiUncategorized => "emoji-uncategorized",
    EmojiInsert => "emoji-insert",
    EmojiAdminLink => "emoji-admin-link",
    EmojiName => "emoji-name",
    EmojiNameHint => "emoji-name-hint",
    EmojiCategory => "emoji-category",
    EmojiImage => "emoji-image",
    EmojiRegistrationHint => "emoji-registration-hint",
    EmojiRegister => "emoji-register",
    EmojiRegistering => "emoji-registering",
    EmojiAliases => "emoji-aliases",
    EmojiLicense => "emoji-license",
    EmojiAllowedRoles => "emoji-allowed-roles",
    EmojiRoleHint => "emoji-role-hint",
    EmojiSensitive => "emoji-sensitive",
    EmojiLocalOnly => "emoji-local-only",
    EmojiImport => "emoji-import",
    EmojiRemoteCatalog => "emoji-remote-catalog",
    EmojiLocalCatalog => "emoji-local-catalog",
    EmojiManualImport => "emoji-manual-import",
    EmojiRemoteHint => "emoji-remote-hint",
    EmojiRemoteEmpty => "emoji-remote-empty",
    EmojiCatalogSearch => "emoji-catalog-search",
    EmojiCatalogReturn => "emoji-catalog-return",
    EmojiDestination => "emoji-destination",
    EmojiReviewImport => "emoji-review-import",
    EmojiSource => "emoji-source",
    EmojiEdit => "emoji-edit",
    EmojiRequestFailed => "emoji-request-failed",
    EmojiOrigin => "emoji-origin",
    EmojiFetchDetail => "emoji-fetch-detail",
    EmojiImportUrl => "emoji-import-url",
    EmojiImportHint => "emoji-import-hint",
    EmojiImporting => "emoji-importing",
    EmojiMetadata => "emoji-metadata",
    EmojiMetadataUpdate => "emoji-metadata-update",
    ReactionAdd => "reaction-add",
    ReactionChoose => "reaction-choose",
    EmojiLoading => "emoji-loading",
    EmojiRetry => "emoji-retry",
    EmojiNoResults => "emoji-no-results",
    EmojiPrevious => "emoji-previous",
    EmojiNext => "emoji-next",
    SettingsTheme => "settings-theme",
    SettingsThemeLight => "settings-theme-light",
    SettingsThemeLightHint => "settings-theme-light-hint",
    SettingsThemeDark => "settings-theme-dark",
    SettingsThemeDarkHint => "settings-theme-dark-hint",
    SettingsAccentCustom => "settings-accent-custom",
    SettingsAccent => "settings-accent",
    SettingsAccentDefault => "settings-accent-default",
    SettingsAccentHint => "settings-accent-hint",
    SettingsFontSize => "settings-font-size",
    SettingsFontSizeVerySmall => "settings-font-size-very-small",
    SettingsFontSizeSmall => "settings-font-size-small",
    SettingsFontSizeNormal => "settings-font-size-normal",
    SettingsFontSizeLarge => "settings-font-size-large",
    SettingsFontSizeVeryLarge => "settings-font-size-very-large",
    SettingsFontSizeHint => "settings-font-size-hint",
}

pub(super) fn emoji_registered(name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("shortcode", format!(":{name}:"));
    format_message("emoji-registered", Some(&args))
}

pub(super) fn emoji_imported(name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("shortcode", format!(":{name}:"));
    format_message("emoji-imported", Some(&args))
}

pub(super) fn emoji_metadata_saved(name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("shortcode", format!(":{name}:"));
    format_message("emoji-metadata-saved", Some(&args))
}

pub(super) fn account_form_title(site: &str, heading: Message) -> String {
    let mut args = FluentArgs::new();
    args.set("site", site);
    format_message(
        match heading {
            Message::InitialSetup => "initial-setup-title",
            Message::Signup => "signup-title",
            _ => "login-title",
        },
        Some(&args),
    )
}

pub(super) fn note_age(seconds: i64) -> Option<String> {
    let (key, amount) = match seconds {
        0..60 => return Some(Message::NoteTimeNow.text()),
        60..3600 => ("note-time-minutes", seconds / 60),
        3600..86400 => ("note-time-hours", seconds / 3600),
        86400..604800 => ("note-time-days", seconds / 86400),
        _ => return None,
    };
    let mut args = FluentArgs::new();
    args.set("count", amount);
    Some(format_message(key, Some(&args)))
}

pub(super) fn deck_move_label(column: &str, earlier: bool) -> String {
    let mut args = FluentArgs::new();
    args.set("column", column);
    format_message(
        if earlier {
            "deck-move-earlier"
        } else {
            "deck-move-later"
        },
        Some(&args),
    )
}

pub(super) fn admin_member_joined(date: String) -> String {
    let mut args = FluentArgs::new();
    args.set("date", date);
    format_message("admin-member-joined", Some(&args))
}

pub(super) fn admin_invitation_label(id: &str, created: bool) -> String {
    let mut args = FluentArgs::new();
    args.set("id", id.rsplit('-').next().unwrap_or(id));
    let key = if created {
        "admin-invitation-created"
    } else {
        "admin-invitation-label"
    };
    format_message(key, Some(&args))
}

pub(super) fn admin_invitation_uses(used: i32, limit: i32) -> String {
    let mut args = FluentArgs::new();
    args.set("used", used);
    args.set("limit", limit);
    format_message("admin-invitation-uses", Some(&args))
}

fn format_message(key: &str, args: Option<&FluentArgs<'_>>) -> String {
    let pattern = KOREAN
        .get_message(key)
        .and_then(|message| message.value())
        .unwrap_or_else(|| panic!("Missing Korean message: {key}"));
    let mut errors = Vec::new();
    let text = KOREAN.format_pattern(pattern, args, &mut errors);
    assert!(
        errors.is_empty(),
        "Invalid Korean message {key}: {errors:?}"
    );
    text.into_owned()
}

#[cfg(test)]
#[test]
fn korean_login_title_formats_site_name() {
    assert_eq!(
        account_form_title("우리 서버", Message::Login),
        "로그인 · \u{2068}우리 서버\u{2069}"
    );
}

#[cfg(test)]
#[test]
fn relative_age_switches_units_and_leaves_distant_dates_absolute() {
    for (seconds, expected) in [
        (0, "방금"),
        (59, "방금"),
        (60, "1분 전"),
        (3599, "59분 전"),
        (3600, "1시간 전"),
        (86400, "1일 전"),
    ] {
        assert_eq!(
            note_age(seconds)
                .unwrap()
                .replace(['\u{2068}', '\u{2069}'], ""),
            expected
        );
    }
    assert_eq!(note_age(-1), None);
    assert_eq!(note_age(604800), None);
}
