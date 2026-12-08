use crate::models::membership::{AdminMemberPage, CreatedSignupInvitation, SignupInvitationPage};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation, SameOrigin};
use dioxus::prelude::*;

#[post("/api/signup/invitation/check", origin: SameOrigin)]
pub async fn check_signup_invitation(token: String) -> Result<bool, ServerFnError> {
    crate::server::membership::check(origin, token).await
}

#[get("/api/admin/members?after", admin: Admin)]
pub async fn admin_members(after: Option<String>) -> Result<AdminMemberPage, ServerFnError> {
    crate::server::membership::members(admin, after).await
}

#[get("/api/admin/invitations?before", admin: Admin)]
pub async fn admin_invitations(
    before: Option<String>,
) -> Result<SignupInvitationPage, ServerFnError> {
    crate::server::membership::invitations(admin, before).await
}

#[post("/api/admin/invitations", admin: AdminMutation)]
pub async fn create_signup_invitation(
    max_uses: i32,
) -> Result<CreatedSignupInvitation, ServerFnError> {
    crate::server::membership::create(admin, max_uses).await
}

#[post("/api/admin/invitations/revoke", admin: AdminMutation)]
pub async fn revoke_signup_invitation(id: String) -> Result<(), ServerFnError> {
    crate::server::membership::revoke(admin, id).await
}
