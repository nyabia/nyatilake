use crate::models::account::{Account, ProfileImage, ProfileView};
use dioxus::prelude::*;

#[post("/api/profile/pins")]
pub async fn set_profile_pin(note_id: String, pinned: bool) -> Result<bool, ServerFnError> {
    crate::server::profile_pins::set(note_id, pinned).await
}

#[post("/api/settings/profile-media")]
pub async fn set_profile_image(
    slot: ProfileImage,
    media_id: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::profile_images::set(slot, media_id).await
}

#[get("/api/users/{username}?before")]
pub async fn profile(
    username: String,
    before: Option<String>,
) -> Result<ProfileView, ServerFnError> {
    crate::server::profiles::profile(username, before).await
}

// The hyphenated path cannot be a stored local username.
#[post("/api/users/open-mention")]
pub async fn open_mentioned_profile(username: String) -> Result<String, ServerFnError> {
    crate::server::profiles::open_mentioned_profile(username).await
}

#[post("/api/settings/profile")]
pub async fn update_profile_settings(
    display_name: String,
    bio: String,
    is_cat: Option<bool>,
) -> Result<Account, ServerFnError> {
    crate::server::settings::update_profile(display_name, bio, is_cat).await
}
