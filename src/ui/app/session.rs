use super::super::*;
use super::live::LiveUpdates;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(in crate::ui) struct SessionView {
    pub(in crate::ui) account: Account,
    pub(in crate::ui) display_mode: DisplayMode,
    #[serde(default)]
    pub(in crate::ui) federation_enabled: bool,
    #[serde(default)]
    pub(in crate::ui) mobile_primary_feed: FeedKind,
    #[serde(default)]
    pub(in crate::ui) dismissed_notices: i16,
    #[serde(default)]
    pub(in crate::ui) appearance: Appearance,
    #[serde(default)]
    pub(in crate::ui) default_visibility: Option<Visibility>,
    #[serde(default)]
    pub(in crate::ui) default_visibility_ready: bool,
    #[serde(default)]
    pub(in crate::ui) unread_notifications: bool,
    pub(in crate::ui) max_upload_bytes: u64,
}

impl SessionView {
    pub(in crate::ui) async fn initial() -> Result<Option<Self>, ()> {
        #[cfg(feature = "server")]
        {
            let viewer = crate::server::auth::request::current_viewer()
                .await
                .map_err(|_| ())?;
            let Some(user) = viewer.user() else {
                return Ok(None);
            };
            let preferences = crate::server::settings::preferences_for(&user.id).await;
            let default_visibility_ready = preferences.is_ok();
            let preferences = preferences.unwrap_or_default();
            let unread_notifications = crate::server::notifications::unread_notifications(&user.id)
                .await
                .unwrap_or_default();
            Ok(Some(Self {
                account: user.account(false),
                display_mode: user.display_mode(),
                federation_enabled: crate::server::config().federation_enabled,
                mobile_primary_feed: preferences.mobile_primary_feed,
                dismissed_notices: preferences.dismissed_notices,
                appearance: preferences.appearance,
                default_visibility: preferences.default_visibility,
                default_visibility_ready,
                unread_notifications,
                max_upload_bytes: crate::server::config().upload_limit_bytes,
            }))
        }
        #[cfg(not(feature = "server"))]
        Self::from_api().await
    }

    #[cfg(any(not(feature = "server"), all(feature = "web", target_arch = "wasm32")))]
    pub(in crate::ui) async fn from_api() -> Result<Option<Self>, ()> {
        let Some(account) = crate::api::auth::current_account().await.map_err(|_| ())? else {
            return Ok(None);
        };
        let session = match crate::api::settings::preferences().await {
            Ok(settings) if settings.account.id == account.id => Self {
                account: settings.account,
                display_mode: settings.display_mode,
                federation_enabled: settings.federation_enabled,
                mobile_primary_feed: settings.mobile_primary_feed,
                dismissed_notices: settings.dismissed_notices,
                appearance: settings.appearance,
                default_visibility: settings.default_visibility,
                default_visibility_ready: true,
                unread_notifications: false,
                max_upload_bytes: settings.max_upload_bytes,
            },
            _ => Self {
                account,
                display_mode: DisplayMode::Single,
                federation_enabled: false,
                mobile_primary_feed: FeedKind::Home,
                dismissed_notices: 0,
                appearance: Appearance::default(),
                default_visibility: None,
                default_visibility_ready: false,
                unread_notifications: false,
                max_upload_bytes: DEFAULT_UPLOAD_BYTES,
            },
        };
        Ok(Some(session))
    }
}

#[derive(Clone, Copy)]
struct QuoteRefreshContext {
    viewer_revision: u64,
    composer_open: bool,
}

#[component]
pub(in crate::ui) fn SessionConnection(recover_session: bool) -> Element {
    let state = use_context::<AppState>();
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_unread_notifications(state);

    let mut quote_context = use_signal(|| None::<QuoteRefreshContext>);
    use_effect(move || {
        let signed_in = state.account.read().is_some();
        let next = QuoteRefreshContext {
            viewer_revision: (state.viewer_revision)(),
            composer_open: (state.composer_open)(),
        };
        if !(state.interactive)() {
            return;
        }
        let should_load = signed_in
            && quote_context.peek().is_none_or(|previous| {
                previous.viewer_revision != next.viewer_revision
                    || (next.composer_open && !previous.composer_open)
            });
        quote_context.set(signed_in.then_some(next));
        if should_load {
            state.refresh_quote_settings();
        }
    });
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        if !recover_session {
            return;
        }
        let revision = *state.viewer_revision.peek();
        let result = SessionView::from_api().await;
        if revision != *state.viewer_revision.peek() {
            return;
        }

        let mut state = state;
        match result {
            Ok(Some(session)) => {
                state.set_account(Some(session.account));
                state.mode.set(session.display_mode);
                state.federation_enabled.set(session.federation_enabled);
                state.mobile_primary_feed.set(session.mobile_primary_feed);
                state.notices.write().dismissed |= session.dismissed_notices;
                state.appearance.set(session.appearance);
                state.max_upload_bytes.set(session.max_upload_bytes);
                if session.default_visibility_ready {
                    state.set_default_visibility(session.default_visibility);
                }
            }
            Ok(None) => state.set_account(None),
            Err(()) => state.session_status.set(SessionStatus::Unavailable),
        }
    });
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = recover_session;
    rsx! {
        if let Some(account) = state.account.read().as_ref() {
            LiveUpdates { key: "{account.id}", account_id: account.id.clone() }
        }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn use_unread_notifications(mut state: AppState) {
    let _refresh = use_resource(move || {
        let viewer = (state.viewer_revision)();
        let revision = (state.notifications_incoming)();
        let account_id = state
            .account
            .peek()
            .as_ref()
            .map(|account| account.id.clone());
        async move {
            let Some(account_id) = account_id else { return };
            let result = crate::api::notifications::unread_notifications(account_id).await;
            if (
                *state.viewer_revision.peek(),
                *state.notifications_incoming.peek(),
            ) != (viewer, revision)
            {
                return;
            }

            match result {
                Ok(unread) if unread != *state.unread_notifications.peek() => {
                    state.unread_notifications.set(unread);
                }
                Err(error) => {
                    state.expire_session(viewer, &error);
                }
                _ => {}
            }
        }
    });
}
