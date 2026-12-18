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
        #[derive(Clone, Copy, PartialEq, Eq)]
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
    OpsLoad => "ops-load",
    OpsPolicy => "ops-policy",
    OpsRefresh => "ops-refresh",
    OpsUsers => "ops-users",
    OpsQueue => "ops-queue",
    OpsAge => "ops-age",
    OpsWeb => "ops-web",
    OpsWorkers => "ops-workers",
    OpsSample => "ops-sample",
    OpsStale => "ops-stale",
    OpsHealthy => "ops-healthy",
    OpsBusy => "ops-busy",
    OpsPool => "ops-pool",
    OpsCpu => "ops-cpu",
    OpsRuntime => "ops-runtime",
    OpsRss => "ops-rss",
    OpsStreams => "ops-streams",
    OpsStreamAccounts => "ops-stream-accounts",
    OpsStreamPeak => "ops-stream-peak",
    OpsOpen => "ops-open",
    OpsClosed => "ops-closed",
    OpsUsersLimit => "ops-users-limit",
    OpsJobsLimit => "ops-jobs-limit",
    OpsAgeLimit => "ops-age-limit",
    OpsApply => "ops-apply",
    OpsRemove => "ops-remove",
    OpsHelp => "ops-help",
    OpsManual => "ops-manual",
    OpsMetrics => "ops-metrics",
    OpsWarm => "ops-warm",
    OpsNoWeb => "ops-no-web",
    OpsNoWorker => "ops-no-worker",
    OpsUsersFull => "ops-users-full",
    OpsJobsFull => "ops-jobs-full",
    OpsQueueOld => "ops-queue-old",
    OpsMargin => "ops-margin",
    OpsReady => "ops-ready",
    OpsOther => "ops-other",
    DeckServerStatus => "deck-server-status",
    DeckServerStatusLoading => "deck-server-status-loading",
    DeckServerStatusUnavailable => "deck-server-status-unavailable",
    DeckServerStatusWeb => "deck-server-status-web",
    DeckServerStatusWorkers => "deck-server-status-workers",
    DeckServerStatusUsers => "deck-server-status-users",
    DeckServerStatusObserved => "deck-server-status-observed",
    NotificationUnread => "notification-unread",
    NotificationRecent => "notification-recent",
    NotificationEarlier => "notification-earlier",
    NotificationRecentFailed => "notification-recent-failed",
    NotificationEarlierFailed => "notification-earlier-failed",
    NotificationRetry => "notification-retry",
    NotificationMarkAll => "notification-mark-all",
    NotificationEmpty => "notification-empty",
    NotificationEmptyDescription => "notification-empty-description",
    NotificationOpenNote => "notification-open-note",
    NotificationWarning => "notification-warning",
    NotificationFollow => "notification-follow",
    NotificationFollowWelcome => "notification-follow-welcome",
    NotificationFollowRequest => "notification-follow-request",
    FollowWelcomeTitle => "profile-follow-welcome",
    FollowWelcomeHint => "profile-follow-welcome-hint",
    ProfileStatsTitle => "profile-stats-title",
    ProfileStatsPosts => "profile-stats-posts",
    ProfileStatsFollowing => "profile-stats-following",
    ProfileStatsFollowers => "profile-stats-followers",
    ProfileStatsPrivate => "profile-stats-private",
    ProfileStatsLocalScope => "profile-stats-local-scope",
    NotificationMention => "notification-mention",
    NotificationRenote => "notification-renote",
    NotificationReaction => "notification-reaction",
    AttachmentHide => "attachment-hide",
    AttachmentReveal => "attachment-reveal",
    AttachmentRevealSensitive => "attachment-reveal-sensitive",
    AttachmentImageHide => "attachment-image-hide",
    AttachmentImageReveal => "attachment-image-reveal",
    AttachmentImageRevealSensitive => "attachment-image-reveal-sensitive",
    NoteBodyExpand => "note-body-expand",
    NoteBodyCollapse => "note-body-collapse",
    AttachmentCrop => "attachment-crop",
    ProfileCropCurrent => "profile-crop-current",
    CropOriginalLoading => "crop-original-loading",
    CropOriginalFailed => "crop-original-failed",
    CropAvatar => "crop-avatar",
    CropBanner => "crop-banner",
    CropAttachment => "crop-attachment",
    CropCancel => "crop-cancel",
    CropOriginal => "crop-original",
    CropAnimatedOriginal => "crop-animated-original",
    CropOriginalTooLarge => "crop-original-too-large",
    CropUnavailable => "crop-unavailable",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropLoading => "crop-loading",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropSourceTooLarge => "crop-source-too-large",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropRatioUnavailable => "crop-ratio-unavailable",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropApply => "crop-apply",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropApplyFrame => "crop-apply-frame",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropAnimation => "crop-animation",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropEncoding => "crop-encoding",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropEncodeFailed => "crop-encode-failed",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropResultTooLarge => "crop-result-too-large",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropStage => "crop-stage",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropMoveHint => "crop-move-hint",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropRatio => "crop-ratio",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropRatioOriginal => "crop-ratio-original",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropRatioFree => "crop-ratio-free",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropZoom => "crop-zoom",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropWidth => "crop-width",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropHeight => "crop-height",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropMoveX => "crop-move-x",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    CropMoveY => "crop-move-y",
    ImageViewer => "image-viewer",
    ImagePrevious => "image-previous",
    ImageNext => "image-next",
    ImageZoomIn => "image-zoom-in",
    ImageZoomOut => "image-zoom-out",
    ImageFit => "image-fit",
    ImageReadingWidth => "image-reading-width",
    ImageNewTab => "image-new-tab",
    ImageDownload => "image-download",
    AttachmentDownloadFailed => "attachment-download-failed",
    ImageClose => "image-close",
    ImageLoadFailed => "image-load-failed",
    ImageLoading => "image-loading",
    ProfileAvatarOpen => "profile-avatar-open",
    AdminHeading => "admin-heading",
    AdminRestricted => "admin-restricted",
    AdminGeneral => "admin-general",
    AdminIcon => "admin-icon",
    AdminIconChoose => "admin-icon-choose",
    AdminIconPreview => "admin-icon-preview",
    AdminIconCurrent => "admin-icon-current",
    AdminIconApply => "admin-icon-apply",
    AdminIconReset => "admin-icon-reset",
    AdminIconBusy => "admin-icon-busy",
    AdminIconSaved => "admin-icon-saved",
    AdminIconRestored => "admin-icon-restored",
    AdminIconFailed => "admin-icon-failed",
    AdminShortName => "admin-short-name",
    AdminShortNameHint => "admin-short-name-hint",
    AdminSoftwareUrl => "admin-software-url",
    AdminSoftwareUrlHint => "admin-software-url-hint",
    AdminDisplayTimezone => "admin-display-timezone",
    AdminDisplayTimezoneHint => "admin-display-timezone-hint",
    AdminDisplayTimezoneSearch => "admin-display-timezone-search",
    SearchSelectCurrent => "search-select-current",
    SearchSelectEmpty => "search-select-empty",
    AdminPolicies => "admin-policies",
    ServerRules => "server-rules",
    SignupRulesLink => "signup-rules-link",
    AdminRulesIntroduction => "admin-rules-introduction",
    AdminRuleText => "admin-rule-text",
    AdminRuleHint => "admin-rule-hint",
    AdminRuleUp => "admin-rule-up",
    AdminRuleDown => "admin-rule-down",
    AdminRuleRemove => "admin-rule-remove",
    AdminRuleAdd => "admin-rule-add",
    AdminStorage => "admin-storage",
    AdminMembers => "admin-members",
    AdminReports => "admin-reports",
    ReportNote => "report-note",
    ReportAccount => "report-account",
    ReportReason => "report-reason",
    ReportReasonPlaceholder => "report-reason-placeholder",
    ReportPrivacy => "report-privacy",
    ReportSent => "report-sent",
    ReportSending => "report-sending",
    ReportSend => "report-send",
    ReportClose => "report-close",
    PollResults => "poll-results",
    PollBackToVote => "poll-back-to-vote",
    PollWeek => "poll-week",
    PollDay => "poll-day",
    PollHour => "poll-hour",
    PollNoDeadline => "poll-no-deadline",
    PollCustom => "poll-custom",
    PollDeadline => "poll-deadline",
    PollInvalidDeadline => "poll-invalid-deadline",
    ReportNoteTarget => "report-note-target",
    ReportStatus => "report-status",
    ReportOpen => "report-open",
    ReportResolved => "report-resolved",
    ReportDismissed => "report-dismissed",
    ReportAll => "report-all",
    ReportUnknown => "report-unknown",
    ReportRetry => "report-retry",
    ReportEmpty => "report-empty",
    ReportPrevious => "report-previous",
    ReportNext => "report-next",
    ReportDetail => "report-detail",
    ReportReporter => "report-reporter",
    ReportTarget => "report-target",
    ReportAccountMissing => "report-account-missing",
    ReportManageAccount => "report-manage-account",
    ReportViewNote => "report-view-note",
    ReportNoteUnavailable => "report-note-unavailable",
    ReportNoSanction => "report-no-sanction",
    ReportHistory => "report-history",
    MemberSearch => "member-search",
    MemberManage => "member-manage",
    MemberActive => "member-active",
    MemberProfile => "member-profile",
    MemberHistory => "member-history",
    MemberHistoryEmpty => "member-history-empty",
    MemberSessions => "member-sessions",
    MemberProtected => "member-protected",
    MemberSuspend => "member-suspend",
    MemberRestore => "member-restore",
    MemberSignOut => "member-sign-out",
    MemberSuspendHint => "member-suspend-hint",
    MemberRestoreHint => "member-restore-hint",
    MemberSignOutHint => "member-sign-out-hint",
    MemberUpdated => "member-updated",
    MemberCancel => "member-cancel",
    MemberConfirm => "member-confirm",
    MemberSuspended => "member-suspended",
    MemberRestored => "member-restored",
    MemberSignedOut => "member-signed-out",
    AdminAll => "admin-all",
    AdminInvitations => "admin-invitations",
    AdminMonitoring => "admin-monitoring",
    AdminExtensions => "admin-extensions",
    ExtensionInstallHint => "extension-install-hint",
    ExtensionSearch => "extension-search",
    ExtensionNotFound => "extension-not-found",
    ExtensionInfo => "extension-info",
    ExtensionWidget => "extension-widget",
    ExtensionPreview => "extension-preview",
    ExtensionDecorations => "extension-decorations",
    ExtensionComposer => "extension-composer",
    ExtensionPresentation => "extension-presentation",
    ExtensionProfile => "extension-profile",
    ExtensionAdminPage => "extension-admin-page",
    ExtensionsEmpty => "extensions-empty",
    ExtensionState => "extension-state",
    ExtensionActive => "extension-active",
    ExtensionInactive => "extension-inactive",
    ExtensionCapabilities => "extension-capabilities",
    ExtensionDisable => "extension-disable",
    ExtensionEnable => "extension-enable",
    AdminPageOpen => "admin-page-open",
    AdminPageSameOriginWarning => "admin-page-same-origin-warning",
    AdminCaptchaTitle => "admin-captcha-title",
    AdminCaptchaHint => "admin-captcha-hint",
    AdminCaptchaActive => "admin-captcha-active",
    AdminCaptchaOff => "admin-captcha-off",
    AdminCaptchaBlocked => "admin-captcha-blocked",
    AdminCaptchaOrigin => "admin-captcha-origin",
    AdminCaptchaOriginMissing => "admin-captcha-origin-missing",
    AdminCaptchaInstall => "admin-captcha-install",
    AdminCaptchaProvider => "admin-captcha-provider",
    AdminCaptchaPackageUnavailable => "admin-captcha-package-unavailable",
    AdminCaptchaSecretMissing => "admin-captcha-secret-missing",
    AdminCaptchaQuizHint => "admin-captcha-quiz-hint",
    AdminCaptchaSiteKey => "admin-captcha-site-key",
    AdminCaptchaSave => "admin-captcha-save",
    ProfileBasics => "profile-basics",
    PublicProfileFields => "profile-public-extension-fields",
    PublicProfileFieldsHint => "profile-public-extension-fields-hint",
    ProfileReload => "profile-reload",
    ProfileUnsetField => "profile-unset-field",
    ProfileDecorationTitle => "profile-decoration-title",
    ProfileDecorationHint => "profile-decoration-hint",
    ProfileDecorationChoice => "profile-decoration-choice",
    ProfileDecorationNone => "profile-decoration-none",
    ProfileDecorationGold => "profile-decoration-gold",
    ProfileDecorationMint => "profile-decoration-mint",
    ProfileDecorationPublish => "profile-decoration-publish",
    ProfileFieldTitle => "profile-field-title",
    ProfileFieldHint => "profile-field-hint",
    ProfileFieldAdd => "profile-field-add",
    ProfileFieldName => "profile-field-name",
    ProfileFieldValue => "profile-field-value",
    ProfileFieldMoveUp => "profile-field-move-up",
    ProfileFieldMoveDown => "profile-field-move-down",
    ProfileFieldRemove => "profile-field-remove",
    DeckModeHint => "deck-mode-hint",
    ColumnInfoHome => "column-info-home",
    ColumnInfoLocal => "column-info-local",
    ColumnInfoSocial => "column-info-social",
    ColumnInfoGlobal => "column-info-global",
    ColumnInfoNotifications => "column-info-notifications",
    ColumnInfoWidgets => "column-info-widgets",
    ColumnInfoEmpty => "column-info-empty",
    ColumnInfoEmptyDeck => "column-info-empty-deck",
    DeckOptions => "deck-options",
    DeckKind => "deck-kind",
    DeckKindSearch => "deck-kind-search",
    DeckNoMatches => "deck-no-matches",
    DeckEmpty => "deck-empty",
    DeckEmptyCell => "deck-empty-cell",
    DeckEmptyLayout => "deck-empty-layout",
    DeckStart => "deck-start",
    DeckWidth => "deck-width",
    DeckWidthAuto => "deck-width-auto",
    DeckWidthFill => "deck-width-fill",
    DeckWidthFixed => "deck-width-fixed",
    DeckWidthPixels => "deck-width-pixels",
    DeckHeight => "deck-height",
    DeckHeightFill => "deck-height-fill",
    DeckHeightFit => "deck-height-fit",
    DeckHeightFixed => "deck-height-fixed",
    DeckHeightPixels => "deck-height-pixels",
    DeckInsert => "deck-insert",
    DeckMove => "deck-move",
    DeckUp => "deck-up",
    DeckDown => "deck-down",
    DeckLeft => "deck-left",
    DeckRight => "deck-right",
    DeckRemove => "deck-remove",
    DeckApply => "deck-apply",
    DeckClose => "deck-close",
    DeckLoading => "deck-loading",
    DeckSaving => "deck-saving",
    DeckLoadError => "deck-load-error",
    DeckSaveError => "deck-save-error",
    DeckConflict => "deck-conflict",
    DeckConflictLoadError => "deck-conflict-load-error",
    DeckStaleEdit => "deck-stale-edit",
    DeckRetry => "deck-retry",
    DeckRetryEdit => "deck-retry-edit",
    DeckDismiss => "deck-dismiss",
    DeckWidget => "deck-widget",
    SingleColumnNavigation => "single-column-navigation",
    WidgetTabEmpty => "widget-tab-empty",
    DeckWidgetContainer => "deck-widget-container",
    DeckWidgetOptions => "deck-widget-options",
    DeckWidgetName => "deck-widget-name",
    DeckWidgetRename => "deck-widget-rename",
    DeckWidgetResetName => "deck-widget-reset-name",
    DeckWidgetCreate => "deck-widget-create",
    DeckWidgetColumnsFull => "deck-widget-columns-full",
    DeckWidgetDiscardPrompt => "deck-widget-discard-prompt",
    DeckWidgetContinueEditing => "deck-widget-continue-editing",
    DeckWidgetDiscard => "deck-widget-discard",
    DeckWidgetBackToEdit => "deck-widget-back-to-edit",
    DeckWidgetNameHint => "deck-widget-name-hint",
    DeckWidgetInvalidName => "deck-widget-invalid-name",
    DeckWidgetNameTaken => "deck-widget-name-taken",
    DeckWidgetSearch => "deck-widget-search",
    DeckWidgetAdd => "deck-widget-add",
    DeckWidgetAdded => "deck-widget-added",
    DeckWidgetOrder => "deck-widget-order",
    DeckWidgetRemove => "deck-widget-remove",
    DeckWidgetEmpty => "deck-widget-empty",
    DeckWidgetFull => "deck-widget-full",
    DeckWidgetNoCatalog => "deck-widget-no-catalog",
    DeckWidgetDisabled => "deck-widget-disabled",
    DeckWidgetLoading => "deck-widget-loading",
    DeckWidgetLoadError => "deck-widget-load-error",
    DeckWidgetUnavailable => "deck-widget-unavailable",
    DeckInvalidSize => "deck-invalid-size",
    DeckApplyBeforeArrange => "deck-apply-before-arrange",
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
    QueueProblemTitle => "queue-problem-title",
    QueueProblemRuntime => "queue-problem-runtime",
    QueueProblemStream => "queue-problem-stream",
    QueueProblemConsumer => "queue-problem-consumer",
    QueueProblemTimeout => "queue-problem-timeout",
    QueueProblemUnknown => "queue-problem-unknown",
    QueueFailuresTitle => "queue-failures-title",
    QueueFailuresEmpty => "queue-failures-empty",
    QueueFailuresRefresh => "queue-failures-refresh",
    QueueFailureDetail => "queue-failure-detail",
    QueueFailureSequence => "queue-failure-sequence",
    QueueFailureKind => "queue-failure-kind",
    QueueFailurePeer => "queue-failure-peer",
    QueueFailureState => "queue-failure-state",
    QueueFailureAttempts => "queue-failure-attempts",
    QueueFailureReason => "queue-failure-reason",
    QueueReasonUnavailable => "queue-reason-unavailable",
    QueueReasonRecipient => "queue-reason-recipient",
    QueueReasonOther => "queue-reason-other",
    QueueFailureFailedAt => "queue-failure-failed-at",
    QueueFailureNextAttempt => "queue-failure-next-attempt",
    QueueStateFailed => "queue-state-failed",
    QueueStateCancelled => "queue-state-cancelled",
    QueueStateRetrying => "queue-state-retrying",
    QueueStateLeased => "queue-state-leased",
    QueueStateQueued => "queue-state-queued",
    QueueStateDelivered => "queue-state-delivered",
    QueueRetry => "queue-retry",
    QueueRetryConfirm => "queue-retry-confirm",
    QueueRetryConfirmAction => "queue-retry-confirm-action",
    QueueRetryCancel => "queue-retry-cancel",
    QueueRetryUnavailable => "queue-retry-unavailable",
    QueueRetryScheduled => "queue-retry-scheduled",
    QueueRetryFailed => "queue-retry-failed",
    QueueDiagnosticsCopy => "queue-diagnostics-copy",
    QueueDiagnosticsCopied => "queue-diagnostics-copied",
    QueueDiagnosticsSelect => "queue-diagnostics-select",
    QueueDiagnosticsObserved => "queue-diagnostics-observed",
    QueueDetailDiagnostics => "queue-detail-diagnostics",
    MonitoringViews => "monitoring-views",
    MonitoringQueues => "monitoring-queues",
    MonitoringQueueOverview => "monitoring-queue-overview",
    MonitoringQueueUnavailable => "monitoring-queue-unavailable",
    MonitoringDeliveries => "monitoring-deliveries",
    MonitoringLive => "monitoring-live",
    MonitoringQueueHistory => "monitoring-queue-history",
    MonitoringQueueHistoryHint => "monitoring-queue-history-hint",
    MonitoringDeliveryHistory => "monitoring-delivery-history",
    MonitoringBrokerHistory => "monitoring-broker-history",
    MonitoringConnection => "monitoring-connection",
    MonitoringConnectionDetails => "monitoring-connection-details",
    MonitoringConnected => "monitoring-connected",
    MonitoringConnecting => "monitoring-connecting",
    MonitoringDisconnected => "monitoring-disconnected",
    MonitoringDueAge => "monitoring-due-age",
    MonitoringOutboxAge => "monitoring-outbox-age",
    MonitoringCheck => "monitoring-check",
    MonitoringHealthy => "monitoring-healthy",
    MonitoringUnknown => "monitoring-unknown",
    MonitoringNoAlert => "monitoring-no-alert",
    MonitoringCheckFailures => "monitoring-check-failures",
    MonitoringCheckDelay => "monitoring-check-delay",
    MonitoringCheckConnection => "monitoring-check-connection",
    MonitoringCheckPull => "monitoring-check-pull",
    MonitoringFailuresAction => "monitoring-failures-action",
    MonitoringWaitersHint => "monitoring-waiters-hint",
    MonitoringNoSamples => "monitoring-no-samples",
    MonitoringSamplesZero => "monitoring-samples-zero",
    MonitoringHistoryError => "monitoring-history-error",
    MonitoringChartValues => "monitoring-chart-values",
    MonitoringCount => "monitoring-count",
    MonitoringHourlyCount => "monitoring-hourly-count",
    PeerRetirementTitle => "peer-retirement-title",
    PeerRetirementHint => "peer-retirement-hint",
    PeerRetirementAuthority => "peer-retirement-authority",
    PeerRetirementLookup => "peer-retirement-lookup",
    PeerRetirementOpen => "peer-retirement-open",
    PeerRetirementStopped => "peer-retirement-stopped",
    PeerRetirementActive => "peer-retirement-active",
    PeerRetirementAccounts => "peer-retirement-accounts",
    PeerRetirementNotes => "peer-retirement-notes",
    PeerRetirementMedia => "peer-retirement-media",
    PeerRetirementFollows => "peer-retirement-follows",
    PeerRetirementPending => "peer-retirement-pending",
    PeerRetirementStop => "peer-retirement-stop",
    PeerRetirementResume => "peer-retirement-resume",
    PeerRetirementPrepare => "peer-retirement-prepare",
    PeerRetirementWarning => "peer-retirement-warning",
    PeerRetirementConfirm => "peer-retirement-confirm",
    PeerRetirementPurge => "peer-retirement-purge",
    PeerRetirementError => "peer-retirement-error",
    PeerRetirementDone => "peer-retirement-done",
    PeerTitle => "peer-status-title",
    PeerHint => "peer-status-hint",
    PeerSearch => "peer-status-search",
    PeerInvalidSearch => "peer-status-invalid-search",
    PeerLoading => "peer-status-loading",
    PeerEmpty => "peer-status-empty",
    PeerNoMatch => "peer-status-no-match",
    PeerEmptyPage => "peer-status-empty-page",
    PeerLoadError => "peer-status-load-error",
    PeerPages => "peer-status-pages",
    PeerOutbound => "peer-status-outbound",
    PeerInbound => "peer-status-inbound",
    PeerSuccess => "peer-status-success",
    PeerTemporary => "peer-status-temporary",
    PeerRejected => "peer-status-rejected",
    PeerUnobserved => "peer-status-unobserved",
    PeerLastHttp => "peer-status-last-http",
    PeerLastSuccess => "peer-status-last-success",
    PeerNoSuccess => "peer-status-no-success",
    PeerNextOutboundRetry => "peer-status-next-outbound-retry",
    PeerFilter => "peer-status-filter",
    PeerFilterAll => "peer-status-filter-all",
    PeerFilterProblems => "peer-status-filter-problems",
    PeerFilterSuccessful => "peer-status-filter-successful",
    PeerSort => "peer-status-sort",
    PeerSortProblems => "peer-status-sort-problems",
    PeerSortRecent => "peer-status-sort-recent",
    PeerSortAddress => "peer-status-sort-address",
    PeerFleetHistory => "peer-status-fleet-history",
    PeerFleetHint => "peer-status-fleet-hint",
    PeerOpenHistory => "peer-status-open-history",
    PeerCloseHistory => "peer-status-close-history",
    PeerTrafficHistory => "peer-status-traffic-history",
    PeerOutboundErrors => "peer-status-outbound-errors",
    PeerInboundErrors => "peer-status-inbound-errors",
    PeerNoHttp => "peer-status-no-http",
    PeerTotalsHint => "peer-status-totals-hint",
    PeerRefreshHistory => "peer-status-refresh-history",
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
    NoteActionPin => "note-action-pin",
    NoteActionUnpin => "note-action-unpin",
    ProfilePinnedNotes => "profile-pinned-notes",
    NoteActionMore => "note-action-more",
    NoteActionCopy => "note-action-copy",
    NoteActionEdit => "note-action-edit",
    NoteActionRedraft => "note-action-redraft",
    NoteActionCopied => "note-action-copied",
    NoteActionSelect => "note-action-select",
    NoteActionThread => "note-action-thread",
    NoteActionViewPublic => "note-action-view-public",
    NoteActionViewRemote => "note-action-view-remote",
    NoteOriginMissing => "note-origin-missing",
    NoteActionRemove => "note-action-remove",
    NoteActionReply => "note-action-reply",
    NoteActionLoginToReply => "note-action-login-to-reply",
    NoteActionViewReplies => "note-action-view-replies",
    NoteActionShare => "note-action-share",
    NoteActionRenoteUndo => "note-action-renote-undo",
    NoteActionRenoteHome => "note-action-renote-home",
    NoteActionRenotePublic => "note-action-renote-public",
    NoteActionRenoteOptions => "note-action-renote-options",
    NoteActionRenoteQuoteOptions => "note-action-renote-quote-options",
    NoteActionRenote => "note-action-renote",
    NoteActionRenoteQuote => "note-action-renote-quote",
    NoteActionRenoteRepeat => "note-action-renote-repeat",
    NoteActionQuoteRemote => "note-action-quote-remote",
    NoteActionQuote => "note-action-quote",
    NoteActionQuoteLink => "note-action-quote-link",
    NoteRevisions => "note-revisions",
    RevisionBack => "revision-back",
    RevisionLatest => "revision-latest",
    RevisionOlder => "revision-older",
    RevisionClose => "revision-close",
    RevisionOriginal => "revision-original",
    RevisionWarning => "revision-warning",
    RevisionBody => "revision-body",
    RevisionEmptyValue => "revision-empty-value",
    RevisionEmptyPage => "revision-empty-page",
    RevisionMissingComparison => "revision-missing-comparison",
    RevisionShowVersion => "revision-show-version",
    RevisionRevealDiff => "revision-reveal-diff",
    RevisionLegend => "revision-legend",
    RevisionUnchanged => "revision-unchanged",
    RevisionAdded => "revision-added",
    RevisionRemoved => "revision-removed",
    RevisionChangeEnd => "revision-change-end",
    EditBody => "edit-body",
    EditDescription => "edit-description",
    EditFederationNotice => "edit-federation-notice",
    EditUnavailable => "edit-unavailable",
    EditLoadFailed => "edit-load-failed",
    EditRetry => "edit-retry",
    EditConflict => "edit-conflict",
    EditRebase => "edit-rebase",
    EditLatest => "edit-latest",
    EditSaving => "edit-saving",
    EditSaveFailed => "edit-save-failed",
    RevisionHint => "revision-hint",
    RevisionSave => "revision-save",
    PublishStatus => "publish-status",
    PublishQueued => "publish-queued",
    PublishPosting => "publish-posting",
    PublishPostFailed => "publish-post-failed",
    PublishAccountChanged => "publish-account-changed",
    PublishRedraftConflict => "publish-redraft-conflict",
    PublishQueue => "publish-queue",
    PublishEmpty => "publish-empty",
    PublishProcessing => "publish-processing",
    PublishRestore => "publish-restore",
    PublishRestoreBusy => "publish-restore-busy",
    PublishSensitive => "publish-sensitive",
    PublishQuote => "publish-quote",
    PublishRemoveQuote => "publish-remove-quote",
    QuotePermission => "quote-permission",
    QuoteWarning => "quote-warning",
    NoticeClose => "notice-close",
    NoticeSaveFailed => "notice-save-failed",
    SearchScopeHint => "search-scope-hint",
    SearchAccountsGuide => "search-accounts-guide",
    SearchNotesGuide => "search-notes-guide",
    SearchRetry => "search-retry",
    SearchFailed => "search-failed",
    ProfileLoadFailed => "profile-load-failed",
    SearchMoreLoading => "search-more-loading",
    SearchRemoteOffer => "search-remote-offer",
    DirectRedraftKeep => "direct-redraft-keep",
    DirectRedraftMentions => "direct-redraft-mentions",
    DirectReplyManual => "direct-reply-manual",
    DirectReplyMentions => "direct-reply-mentions",
    DirectRecipientsHint => "direct-recipients-hint",
    ReplyScopeHint => "reply-scope-hint",
    QuoteSettingsLoadFailed => "quote-settings-load-failed",
    QuoteSettingsLoading => "quote-settings-loading",
    QuoteSettingsRetry => "quote-settings-retry",
    PublishReply => "publish-reply",
    PublishRetry => "publish-retry",
    NoteRenoted => "note-renoted",
    NoteRenoteUnavailable => "note-renote-unavailable",
    NoteDetailUnavailable => "note-detail-unavailable",
    NoteDetailUnavailableHint => "note-detail-unavailable-hint",
    NoteDetailLoginHint => "note-detail-login-hint",
    NoteDetailEarlierContextUnavailable => "note-detail-earlier-context-unavailable",
    NoteDetailRemoteRepliesEmpty => "note-detail-remote-replies-empty",
    NoteDetailSearch => "note-detail-search",
    NoteDetailLoadError => "note-detail-load-error",
    NoteDetailTimeline => "note-detail-timeline",
    NoteTimeNow => "note-time-now",
    YoutubeEmbedTitle => "youtube-embed-title",
    Bookmarks => "bookmarks",
    BookmarksEmpty => "bookmarks-empty",
    BookmarksHint => "bookmarks-hint",
    BookmarksPrevious => "bookmarks-previous",
    BookmarksNext => "bookmarks-next",
    BookmarksRetry => "bookmarks-retry",
    BookmarkFolders => "bookmark-folders",
    BookmarkFileNote => "bookmark-file-note",
    BookmarkPickHint => "bookmark-pick-hint",
    BookmarkView => "bookmark-view",
    BookmarkAll => "bookmark-all",
    BookmarkNewName => "bookmark-new-name",
    BookmarkCreateFolder => "bookmark-create-folder",
    BookmarkCreateAndSave => "bookmark-create-and-save",
    BookmarkDeleteFolder => "bookmark-delete-folder",
    BookmarkKeepNotes => "bookmark-keep-notes",
    BookmarkConfirmDelete => "bookmark-confirm-delete",
    BookmarkCancel => "bookmark-cancel",
    BookmarkClose => "bookmark-close",
    BookmarkRemoved => "bookmark-removed",
    BookmarkUndo => "bookmark-undo",
    ShortcutGuideTitle => "shortcut-guide-title",
    ShortcutGuideMenu => "shortcut-guide-menu",
    ShortcutGuideClose => "shortcut-guide-close",
    ShortcutGuideApp => "shortcut-guide-app",
    ShortcutGuideOpen => "shortcut-guide-open",
    ShortcutGuideCloseAction => "shortcut-guide-close-action",
    ShortcutGuideTimeline => "shortcut-guide-timeline",
    ShortcutGuideFocused => "shortcut-guide-focused",
    ShortcutGuideFocusHint => "shortcut-guide-focus-hint",
    ShortcutGuideFocus => "shortcut-guide-focus",
    ShortcutGuideNext => "shortcut-guide-next",
    ShortcutGuidePrevious => "shortcut-guide-previous",
    ShortcutGuideNewNote => "shortcut-guide-new-note",
    ShortcutGuideDetail => "shortcut-guide-detail",
    ShortcutGuideReply => "shortcut-guide-reply",
    ShortcutGuideReaction => "shortcut-guide-reaction",
    ShortcutGuideRenote => "shortcut-guide-renote",
    ShortcutGuideMore => "shortcut-guide-more",
    ShortcutGuideComposer => "shortcut-guide-composer",
    ShortcutGuideSubmit => "shortcut-guide-submit",
    MobileColumns => "mobile-columns",
    MobileLiveReconnect => "mobile-live-reconnect",
    QuoteHasNested => "quote-has-nested",
    QuoteOpenOriginal => "quote-open-original",
    ReplyParentWarning => "reply-parent-warning",
    ReplyParentEmpty => "reply-parent-empty",
    ReplyParentNewTab => "reply-parent-new-tab",
    NavigationMore => "navigation-more",
    NavigationAccount => "navigation-account",
    SwitchToSingle => "navigation-switch-to-single",
    SwitchToDeck => "navigation-switch-to-deck",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    LogoutConfirm => "logout-confirm",
    MobileColumnSearch => "mobile-column-search",
    MobileColumnNoMatch => "mobile-column-no-match",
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
    SignupFailed => "signup-failed",
    SignupPasswordHint => "signup-password-hint",
    SignupCaptchaPrivacy => "signup-captcha-privacy",
    SignupCaptchaLoad => "signup-captcha-load",
    SignupCaptchaLoading => "signup-captcha-loading",
    SignupCaptchaUnavailable => "signup-captcha-unavailable",
    SignupCaptchaRetry => "signup-captcha-retry",
    SignupQuizStep => "signup-quiz-step",
    SignupCredentialsStep => "signup-credentials-step",
    SignupQuizContinue => "signup-quiz-continue",
    SignupQuizVerifying => "signup-quiz-verifying",
    SignupQuizIncomplete => "signup-quiz-incomplete",
    SignupQuizVerifyFailed => "signup-quiz-verify-failed",
    SignupQuizPrompt => "signup-quiz-prompt",
    SignupQuizAnswerLabel => "signup-quiz-answer-label",
    SignupQuizAnswerPlaceholder => "signup-quiz-answer-placeholder",
    SignupQuizChoicesHint => "signup-quiz-choices-hint",
    SignupQuizConsumed => "signup-quiz-consumed",
    SignupQuizExhausted => "signup-quiz-exhausted",
    SignupQuizRedraw => "signup-quiz-redraw",
    SignupQuizRedrawing => "signup-quiz-redrawing",
    SignupQuizRedrawFailed => "signup-quiz-redraw-failed",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SignupCaptchaPrompt => "signup-captcha-prompt",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SignupCaptchaSolved => "signup-captcha-solved",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SignupCaptchaExpired => "signup-captcha-expired",
    OpenRegistration => "open-registration",
    LoginUsername => "login-username",
    LoginPassword => "login-password",
    LoginOtpHint => "login-otp-hint",
    LoginOtpLabel => "login-otp-label",
    LoginOtpSubmit => "login-otp-submit",
    LoginOtpBack => "login-otp-back",
    LoginSubmitting => "login-submitting",
    LoginThrottled => "login-throttled",
    LoginInvalid => "login-invalid",
    LoginOtpInvalid => "login-otp-invalid",
    LoginUnavailable => "login-unavailable",
    EmailAddress => "email-address",
    EmailSendCode => "email-send-code",
    EmailSending => "email-sending",
    EmailResendCode => "email-resend-code",
    EmailCode => "email-code",
    EmailCodeSent => "email-code-sent",
    EmailUnavailable => "email-unavailable",
    EmailTryAgain => "email-try-again",
    EmailChangeAddress => "email-change-address",
    SignupEmailHint => "signup-email-hint",
    ForgotPassword => "forgot-password",
    ForgotPasswordHint => "forgot-password-hint",
    ForgotPasswordSent => "forgot-password-sent",
    ResetPassword => "reset-password",
    ResetPasswordBusy => "reset-password-busy",
    ResetPasswordSaved => "reset-password-saved",
    ResetPasswordBack => "reset-password-back",
    AccountEmail => "account-email",
    AccountEmailHint => "account-email-hint",
    AccountEmailNone => "account-email-none",
    AccountEmailVerified => "account-email-verified",
    AccountEmailAdd => "account-email-add",
    AccountEmailChange => "account-email-change",
    AccountEmailRemove => "account-email-remove",
    AccountEmailRemoveHint => "account-email-remove-hint",
    AccountEmailSave => "account-email-save",
    AccountEmailSaved => "account-email-saved",
    AccountEmailRemoved => "account-email-removed",
    AccountEmailPaused => "account-email-paused",
    AccountLoginSecurity => "account-login-security",
    AccountLoginMethod => "account-login-method",
    AccountLoginOtp => "account-login-otp",
    AccountLoginOtpHint => "account-login-otp-hint",
    AuthenticatorOff => "authenticator-off",
    AuthenticatorOn => "authenticator-on",
    AuthenticatorEnroll => "authenticator-enroll",
    AuthenticatorBegin => "authenticator-begin",
    AuthenticatorSetupKey => "authenticator-setup-key",
    AuthenticatorSetupHint => "authenticator-setup-hint",
    AuthenticatorKeyWarning => "authenticator-key-warning",
    AuthenticatorEnable => "authenticator-enable",
    AuthenticatorDisable => "authenticator-disable",
    AuthenticatorDisableHint => "authenticator-disable-hint",
    AuthenticatorCancel => "authenticator-cancel",
    AuthenticatorBusy => "authenticator-busy",
    AuthenticatorUnavailable => "authenticator-unavailable",
    AuthenticatorRetry => "authenticator-retry",
    AuthenticatorBeginError => "authenticator-begin-error",
    AuthenticatorEnableError => "authenticator-enable-error",
    AuthenticatorDisableError => "authenticator-disable-error",
    AuthenticatorEnabled => "authenticator-enabled",
    AuthenticatorDisabled => "authenticator-disabled",
    ChangePassword => "change-password",
    ChangePasswordCurrent => "change-password-current",
    ChangePasswordNew => "change-password-new",
    ChangePasswordConfirmation => "change-password-confirmation",
    ChangePasswordMismatch => "change-password-mismatch",
    ChangePasswordBusy => "change-password-busy",
    ChangePasswordSaved => "change-password-saved",
    WithdrawAccount => "withdraw-account",
    WithdrawWarning => "withdraw-warning",
    WithdrawUsername => "withdraw-username",
    WithdrawConfirm => "withdraw-confirm",
    WithdrawSubmit => "withdraw-submit",
    WithdrawBusy => "withdraw-busy",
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
    ComposerMfmSuggestions => "composer-mfm-suggestions",
    EmojiCatalog => "emoji-catalog",
    EmojiPicker => "emoji-picker",
    EmojiPickerSearchLabel => "emoji-picker-search-label",
    EmojiPickerSearchPlaceholder => "emoji-picker-search-placeholder",
    EmojiSearchClear => "emoji-search-clear",
    EmojiRecent => "emoji-recent",
    EmojiPins => "emoji-pins",
    EmojiPinEdit => "emoji-pin-edit",
    EmojiPinHint => "emoji-pin-hint",
    EmojiUnicode => "emoji-unicode",
    EmojiCategories => "emoji-categories",
    EmojiCategoryPrevious => "emoji-category-previous",
    EmojiCategoryNext => "emoji-category-next",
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
    EmojiLocalSearch => "emoji-local-search",
    EmojiCategoryFilter => "emoji-category-filter",
    EmojiAllCategories => "emoji-all-categories",
    EmojiSelectionHint => "emoji-selection-hint",
    EmojiSelectPage => "emoji-select-page",
    EmojiClearPage => "emoji-clear-page",
    EmojiSelectPageGroup => "emoji-select-page-group",
    EmojiClearPageGroup => "emoji-clear-page-group",
    EmojiSelectWholeGroup => "emoji-select-whole-group",
    EmojiClearWholeGroup => "emoji-clear-whole-group",
    EmojiClearSelection => "emoji-clear-selection",
    EmojiBatchTarget => "emoji-batch-target",
    EmojiBatchApply => "emoji-batch-apply",
    EmojiBatchUncategorize => "emoji-batch-uncategorize",
    EmojiBatchApplying => "emoji-batch-applying",
    EmojiPreviewUnavailable => "emoji-preview-unavailable",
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
    ReactionList => "reaction-list",
    ReactionRemove => "reaction-remove",
    ReactionPeople => "reaction-people",
    ReactionClose => "reaction-close",
    ReactionPeopleEmpty => "reaction-people-empty",
    ReactionPeopleError => "reaction-people-error",
    ReactionPeopleMore => "reaction-people-more",
    ReactionPeopleRetry => "reaction-people-retry",
    ReactionPeopleLoading => "reaction-people-loading",
    EmojiLoading => "emoji-loading",
    EmojiRetry => "emoji-retry",
    EmojiNoResults => "emoji-no-results",
    EmojiPrevious => "emoji-previous",
    EmojiNext => "emoji-next",
    SettingsHeading => "settings-heading",
    SettingsSaved => "settings-saved",
    SettingsSaving => "settings-saving",
    SettingsSave => "settings-save",
    SettingsRetry => "settings-retry",
    SettingsSaveFailed => "settings-save-failed",
    SettingsLoadFailed => "settings-load-failed",
    SettingsAccountChanged => "settings-account-changed",
    SettingsUsage => "settings-usage",
    SettingsRefresh => "settings-refresh",
    SettingsStorageFull => "settings-storage-full",
    SettingsUsed => "settings-used",
    SettingsQuota => "settings-quota",
    SettingsUnlimited => "settings-unlimited",
    SettingsRemaining => "settings-remaining",
    SettingsUploadLimit => "settings-upload-limit",
    SettingsBack => "settings-back",
    SettingsSections => "settings-sections",
    SettingsClose => "settings-close",
    SettingsSectionProfile => "settings-section-profile",
    SettingsSectionDisplay => "settings-section-display",
    SettingsSectionPrivacy => "settings-section-privacy",
    SettingsSectionStorage => "settings-section-storage",
    SettingsSectionAccount => "settings-section-account",
    SettingsTheme => "settings-theme",
    SettingsThemeLight => "settings-theme-light",
    SettingsThemeLightHint => "settings-theme-light-hint",
    SettingsThemeDark => "settings-theme-dark",
    SettingsThemeDarkHint => "settings-theme-dark-hint",
    SettingsThemePreview => "settings-theme-preview",
    SettingsThemePreviewTitle => "settings-theme-preview-title",
    SettingsThemePreviewSample => "settings-theme-preview-sample",
    SettingsAccentCustom => "settings-accent-custom",
    SettingsAccent => "settings-accent",
    SettingsAccentDefault => "settings-accent-default",
    SettingsAccentHint => "settings-accent-hint",
    SettingsBackground => "settings-background",
    SettingsBackgroundHint => "settings-background-hint",
    SettingsBackgroundPreview => "settings-background-preview",
    SettingsBackgroundChoose => "settings-background-choose",
    SettingsBackgroundSave => "settings-background-save",
    SettingsBackgroundCancel => "settings-background-cancel",
    SettingsBackgroundRemove => "settings-background-remove",
    SettingsBackgroundBusy => "settings-background-busy",
    SettingsBackgroundSaved => "settings-background-saved",
    SettingsBackgroundRemoved => "settings-background-removed",
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    SettingsBackgroundTooLarge => "settings-background-too-large",
    SettingsBackgroundUnsupported => "settings-background-unsupported",
    SettingsBackgroundStorageError => "settings-background-storage-error",
    SettingsFontSize => "settings-font-size",
    SettingsFontSizeVerySmall => "settings-font-size-very-small",
    SettingsFontSizeSmall => "settings-font-size-small",
    SettingsFontSizeNormal => "settings-font-size-normal",
    SettingsFontSizeLarge => "settings-font-size-large",
    SettingsFontSizeVeryLarge => "settings-font-size-very-large",
    SettingsFontSizeHint => "settings-font-size-hint",
    SettingsFontSizePreview => "settings-font-size-preview",
    SettingsFontSizeSample => "settings-font-size-sample",
    SettingsMobilePrimaryFeed => "settings-mobile-primary-feed",
    SettingsMobilePrimaryFeedHint => "settings-mobile-primary-feed-hint",
    SettingsDefaultVisibility => "settings-default-visibility",
    SettingsDefaultVisibilityLast => "settings-default-visibility-last",
    SettingsDefaultVisibilityLastHint => "settings-default-visibility-last-hint",
    SettingsDefaultVisibilityPublic => "settings-default-visibility-public",
    SettingsDefaultVisibilityPublicHint => "settings-default-visibility-public-hint",
    SettingsDefaultVisibilityHome => "settings-default-visibility-home",
    SettingsDefaultVisibilityHomeHint => "settings-default-visibility-home-hint",
    SettingsDefaultVisibilityFollowers => "settings-default-visibility-followers",
    SettingsDefaultVisibilityFollowersHint => "settings-default-visibility-followers-hint",
    SettingsDefaultVisibilitySpecified => "settings-default-visibility-specified",
    SettingsDefaultVisibilitySpecifiedHint => "settings-default-visibility-specified-hint",
    SettingsDefaultVisibilityHint => "settings-default-visibility-hint",
}

pub(super) fn storage_attachment_limit() -> String {
    let mut args = FluentArgs::new();
    args.set("count", crate::models::compose::MAX_ATTACHMENTS as i64);
    format_message("settings-storage-attachments", Some(&args))
}

pub(super) fn signup_quiz_remaining(count: u16) -> String {
    let mut args = FluentArgs::new();
    args.set("count", i64::from(count));
    format_message("signup-quiz-remaining", Some(&args))
}

pub(super) fn login_retry(seconds: i64) -> String {
    let mut args = FluentArgs::new();
    args.set("seconds", seconds);
    format_message("login-retry", Some(&args))
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn crop_output_size(width: u32, height: u32, scaled: bool) -> String {
    let mut args = FluentArgs::new();
    args.set("width", i64::from(width));
    args.set("height", i64::from(height));
    let key = if scaled {
        "crop-output-scaled"
    } else {
        "crop-output-size"
    };
    format_message(key, Some(&args))
}

pub(super) fn composer_image_preview(name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("name", name);
    format_message("composer-image-preview", Some(&args))
}

pub(super) fn site_icon_size_message(limit: u64, too_large: bool) -> String {
    let mut args = FluentArgs::new();
    args.set("size", super::shared::bytes_label(limit as i64));
    format_message(
        if too_large {
            "admin-icon-too-large"
        } else {
            "admin-icon-hint"
        },
        Some(&args),
    )
}

pub(super) fn revision_number(revision: i32) -> String {
    let mut args = FluentArgs::new();
    args.set("revision", i64::from(revision));
    format_message("revision-number", Some(&args))
}

pub(super) fn revision_comparison(older: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("older", older);
    format_message("revision-comparison", Some(&args))
}

pub(super) fn publish_upload(key: &'static str, ordinal: usize, total: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("ordinal", ordinal as i64);
    args.set("total", total as i64);
    format_message(key, Some(&args))
}

pub(super) fn view_reply_count(count: i64) -> String {
    let mut args = FluentArgs::new();
    args.set("count", count);
    format_message("note-action-view-reply-count", Some(&args))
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

pub(super) fn emoji_group_count(label: &str, count: i64) -> String {
    let mut args = FluentArgs::new();
    args.set("label", label);
    args.set("count", count);
    format_message("emoji-group-count", Some(&args))
}

pub(super) fn emoji_select_row(name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("shortcode", format!(":{name}:"));
    format_message("emoji-select-row", Some(&args))
}

pub(super) fn emoji_selection_count(count: usize, hidden: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("count", count);
    args.set("hidden", hidden);
    format_message("emoji-selection-count", Some(&args))
}

pub(super) fn emoji_group_selection(selected: usize, total: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("selected", selected);
    args.set("total", total);
    format_message("emoji-group-selection", Some(&args))
}

pub(super) fn emoji_categories_applied(count: usize, category: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("count", count);
    args.set("category", category);
    format_message("emoji-categories-applied", Some(&args))
}

pub(super) fn note_age(seconds: i64) -> Option<String> {
    let (key, amount) = match seconds {
        0..60 => return Some(Message::NoteTimeNow.text()),
        60..3600 => ("note-time-minutes", seconds / 60),
        3600..86400 => ("note-time-hours", seconds / 3600),
        86400.. => ("note-time-days", seconds / 86400),
        _ => return None,
    };
    let mut args = FluentArgs::new();
    args.set("count", amount);
    Some(format_message(key, Some(&args)))
}

pub(super) fn reaction_chip_label(emoji: &str, count: i64) -> String {
    let mut args = FluentArgs::new();
    args.set("emoji", emoji);
    args.set("count", count);
    format_message("reaction-chip-label", Some(&args))
}

pub(super) fn deck_cell_label(column: &str, number: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("column", column);
    args.set("number", number as i64);
    format_message("deck-cell-label", Some(&args))
}

pub(super) fn column_top_label(column: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("column", column);
    format_message("column-scroll-top", Some(&args))
}

pub(super) fn column_info_label(column: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("column", column);
    format_message("column-info-label", Some(&args))
}

pub(super) fn deck_gear_label(cell: String) -> String {
    let mut args = FluentArgs::new();
    args.set("cell", cell);
    format_message("deck-gear-label", Some(&args))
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

pub(super) fn queue_failure_label(
    kind: &str,
    peer: &str,
    state: &str,
    reason: &str,
    failed_at: &str,
) -> String {
    let mut args = FluentArgs::new();
    args.set("kind", kind);
    args.set("peer", peer);
    args.set("state", state);
    args.set("reason", reason);
    args.set("failed_at", failed_at);
    format_message("queue-failure-label", Some(&args))
}

pub(super) fn profile_field_row(number: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("number", number as i64);
    format_message("profile-field-row", Some(&args))
}

pub(super) fn admin_rules_guide() -> String {
    use crate::models::site::{
        SERVER_RULE_HINT_LIMIT, SERVER_RULE_LIMIT, SERVER_RULE_TEXT_LIMIT, SERVER_RULE_TOTAL_BYTES,
    };

    let mut args = FluentArgs::new();
    args.set("count", SERVER_RULE_LIMIT as i64);
    args.set("text", SERVER_RULE_TEXT_LIMIT as i64);
    args.set("hint", SERVER_RULE_HINT_LIMIT as i64);
    args.set("kib", (SERVER_RULE_TOTAL_BYTES / 1024) as i64);
    format_message("admin-rules-guide", Some(&args))
}

pub(super) fn server_rule_number(number: usize) -> String {
    numbered_rule_message("server-rule-number", number)
}

pub(super) fn server_rule_permalink(number: usize) -> String {
    numbered_rule_message("server-rule-permalink", number)
}

fn numbered_rule_message(key: &str, number: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("number", number as i64);
    format_message(key, Some(&args))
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
fn relative_age_switches_units_and_skips_future_dates() {
    for (seconds, expected) in [
        (0, "방금"),
        (59, "방금"),
        (60, "1분 전"),
        (3599, "59분 전"),
        (3600, "1시간 전"),
        (86400, "1일 전"),
        (604800, "7일 전"),
    ] {
        assert_eq!(
            note_age(seconds)
                .unwrap()
                .replace(['\u{2068}', '\u{2069}'], ""),
            expected
        );
    }
    assert_eq!(note_age(-1), None);
}
