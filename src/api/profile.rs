use crate::models::account::{Account, ProfileImage, ProfileView};
#[cfg(feature = "server")]
use crate::server::auth::request::{MemberMutation, OptionalViewer};
use dioxus::prelude::*;

#[post("/api/profile/pins", member: MemberMutation)]
pub async fn set_profile_pin(note_id: String, pinned: bool) -> Result<bool, ServerFnError> {
    crate::server::profile_pins::set(&member.user().id, note_id, pinned).await
}

#[post("/api/settings/profile-media", member: MemberMutation)]
pub async fn set_profile_image(
    slot: ProfileImage,
    media_id: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::profile_images::set(member.user(), slot, media_id).await
}

#[get("/api/users/{username}?before", viewer: OptionalViewer)]
pub async fn profile(
    username: String,
    before: Option<String>,
) -> Result<ProfileView, ServerFnError> {
    crate::server::profiles::profile_as(username, before, viewer.id()).await
}

// The hyphenated path cannot be a stored local username.
#[post("/api/users/open-mention", member: MemberMutation)]
pub async fn open_mentioned_profile(username: String) -> Result<String, ServerFnError> {
    crate::server::profiles::open_mentioned_profile(member.into_user(), username).await
}

#[post("/api/settings/profile", member: MemberMutation)]
pub async fn update_profile_settings(
    display_name: String,
    bio: String,
    is_cat: Option<bool>,
) -> Result<Account, ServerFnError> {
    crate::server::settings::update_profile(member.into_user(), display_name, bio, is_cat).await
}
