#[cfg(feature = "server")]
use crate::models::preferences::UpdateSettings;
use crate::models::{
    deck::{DeckLayout, SavedDeck},
    feed::FeedKind,
    membership::AccountMediaQuota,
    note::Visibility,
    preferences::{Appearance, DisplayMode, UserSettings},
};
use dioxus::prelude::*;

#[get("/api/settings")]
pub async fn settings() -> Result<UserSettings, ServerFnError> {
    crate::server::settings::get().await
}

#[cfg(feature = "server")]
#[post("/api/settings")]
pub async fn update_settings(input: UpdateSettings) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update(input).await
}

#[post("/api/settings/display")]
pub async fn update_display_settings(
    display_mode: DisplayMode,
) -> Result<DisplayMode, ServerFnError> {
    crate::server::settings::update_display(display_mode).await
}

#[post("/api/settings/mobile-primary-feed")]
pub async fn update_mobile_primary_feed(
    feed: FeedKind,
    expected_account_id: Option<String>,
) -> Result<FeedKind, ServerFnError> {
    crate::server::settings::update_mobile_primary_feed(feed, expected_account_id.as_deref()).await
}

#[get("/api/settings/deck?expected_account")]
pub async fn deck_layout(expected_account: String) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::get(&expected_account).await
}

#[post("/api/settings/deck")]
pub async fn save_deck_layout(
    expected_account: String,
    expected_revision: i64,
    layout: DeckLayout,
) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::save(&expected_account, expected_revision, layout).await
}

#[post("/api/settings/appearance")]
pub async fn update_appearance_settings(
    appearance: Appearance,
) -> Result<Appearance, ServerFnError> {
    crate::server::settings::update_appearance(appearance).await
}

#[post("/api/settings/default-visibility")]
pub async fn update_default_visibility(
    default_visibility: Option<Visibility>,
) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update_default_visibility(default_visibility).await
}

#[post("/api/settings/media-quota")]
pub async fn set_media_quota(
    username: String,
    quota: AccountMediaQuota,
) -> Result<(), ServerFnError> {
    crate::server::settings::set_quota(username, quota).await
}
