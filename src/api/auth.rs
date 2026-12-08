#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation, OptionalViewer, SameOrigin};
use crate::{contracts::auth::CaptchaProof, models::account::Account};
use dioxus::prelude::*;

#[get("/api/session", viewer: OptionalViewer)]
pub async fn current_account() -> Result<Option<Account>, ServerFnError> {
    Ok(viewer.user().map(|user| user.account(false)))
}

#[post("/api/signup", origin: SameOrigin)]
pub(crate) async fn signup(
    username: String,
    password: String,
    captcha: Option<CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(origin, username, password, None, captcha).await
}

#[post("/api/signup/invitation", origin: SameOrigin)]
pub(crate) async fn signup_with_invitation(
    username: String,
    password: String,
    token: String,
    captcha: Option<CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(origin, username, password, Some(token), captcha).await
}

#[post("/api/login", origin: SameOrigin)]
pub async fn login(
    username: String,
    password: String,
    code: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::login(origin, username, password, code).await
}

#[post("/api/logout", origin: SameOrigin)]
pub async fn logout() -> Result<(), ServerFnError> {
    crate::server::auth::logout(origin).await
}

#[post("/api/settings/password", session: MemberMutation)]
pub async fn change_password(
    current_password: String,
    new_password: String,
) -> Result<(), ServerFnError> {
    crate::server::auth::change_password(session, current_password, new_password).await
}

#[get("/api/settings/authenticator", session: Member)]
pub async fn authenticator_enabled() -> Result<bool, ServerFnError> {
    crate::server::auth::authenticator_enabled(&session.user().id).await
}

#[post("/api/settings/authenticator/begin", session: MemberMutation)]
pub async fn begin_authenticator(current_password: String) -> Result<String, ServerFnError> {
    crate::server::auth::begin_authenticator(session, current_password).await
}

#[post("/api/settings/authenticator/enable", session: MemberMutation)]
pub async fn enable_authenticator(code: String) -> Result<(), ServerFnError> {
    crate::server::auth::enable_authenticator(session, code).await
}

#[post("/api/settings/authenticator/disable", session: MemberMutation)]
pub async fn disable_authenticator(
    current_password: String,
    code: String,
) -> Result<(), ServerFnError> {
    crate::server::auth::disable_authenticator(session, current_password, code).await
}
