#[cfg(feature = "server")]
use crate::models::preferences::UpdateSettings;
use crate::models::{
    deck::{DeckLayout, SavedDeck},
    feed::FeedKind,
    membership::AccountMediaQuota,
    note::Visibility,
    preferences::{
        Appearance, AppearanceFields, DisplayMode, Notice, UserSettings, ViewerSettings,
    },
};
#[cfg(feature = "server")]
use crate::server::auth::request::{AdminMutation, Member, MemberMutation};
use dioxus::prelude::*;

#[get("/api/settings", member: Member)]
pub async fn settings() -> Result<UserSettings, ServerFnError> {
    crate::server::settings::for_user(member.user()).await
}

#[get("/api/settings/preferences", member: Member)]
pub async fn preferences() -> Result<ViewerSettings, ServerFnError> {
    crate::server::settings::viewer_for_user(member.user()).await
}

#[cfg(feature = "server")]
#[post("/api/settings", member: MemberMutation)]
pub async fn update_settings(input: UpdateSettings) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update_as(input, member.into_user()).await
}

#[post("/api/settings/display", member: MemberMutation)]
pub async fn update_display_settings(
    display_mode: DisplayMode,
    expected_account_id: Option<String>,
) -> Result<DisplayMode, ServerFnError> {
    crate::server::settings::update_display(
        member.into_user(),
        display_mode,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/settings/mobile-primary-feed", member: MemberMutation)]
pub async fn update_mobile_primary_feed(
    feed: FeedKind,
    expected_account_id: Option<String>,
) -> Result<FeedKind, ServerFnError> {
    crate::server::settings::update_mobile_primary_feed(
        &member.user().id,
        feed,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/settings/dismiss-notice", member: MemberMutation)]
pub async fn dismiss_notice(
    expected_account: String,
    notice: Notice,
) -> Result<i16, ServerFnError> {
    crate::server::settings::dismiss_notice(&member.user().id, &expected_account, notice).await
}

#[get("/api/settings/deck?expected_account", member: Member)]
pub async fn deck_layout(expected_account: String) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::get(&member.user().id, &expected_account).await
}

#[post("/api/settings/deck", member: MemberMutation)]
pub async fn save_deck_layout(
    expected_account: String,
    expected_revision: i64,
    layout: DeckLayout,
) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::save(
        &member.user().id,
        &expected_account,
        expected_revision,
        layout,
    )
    .await
}

#[post("/api/settings/appearance", member: MemberMutation)]
pub async fn update_appearance_settings(
    appearance: Appearance,
    fields: Option<AppearanceFields>,
    expected_account_id: Option<String>,
) -> Result<Appearance, ServerFnError> {
    crate::server::settings::update_appearance(
        &member.user().id,
        appearance,
        fields,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/settings/default-visibility", member: MemberMutation)]
pub async fn update_default_visibility(
    default_visibility: Option<Visibility>,
    expected_account_id: Option<String>,
) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update_default_visibility(
        member.user(),
        default_visibility,
        expected_account_id.as_deref(),
    )
    .await
}

#[post("/api/settings/media-quota", admin: AdminMutation)]
pub async fn set_media_quota(
    username: String,
    quota: AccountMediaQuota,
) -> Result<(), ServerFnError> {
    crate::server::settings::set_quota(admin, username, quota).await
}
