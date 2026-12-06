use crate::models::membership::{AdminMemberPage, CreatedSignupInvitation, SignupInvitationPage};
use dioxus::prelude::*;

#[post("/api/signup/invitation/check")]
pub async fn check_signup_invitation(token: String) -> Result<bool, ServerFnError> {
    crate::server::membership::check(token).await
}

#[get("/api/admin/members?after")]
pub async fn admin_members(after: Option<String>) -> Result<AdminMemberPage, ServerFnError> {
    crate::server::membership::members(after).await
}

#[get("/api/admin/invitations?before")]
pub async fn admin_invitations(
    before: Option<String>,
) -> Result<SignupInvitationPage, ServerFnError> {
    crate::server::membership::invitations(before).await
}

#[post("/api/admin/invitations")]
pub async fn create_signup_invitation(
    max_uses: i32,
) -> Result<CreatedSignupInvitation, ServerFnError> {
    crate::server::membership::create(max_uses).await
}

#[post("/api/admin/invitations/revoke")]
pub async fn revoke_signup_invitation(id: String) -> Result<(), ServerFnError> {
    crate::server::membership::revoke(id).await
}
