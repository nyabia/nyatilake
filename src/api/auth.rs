#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation, OptionalViewer, Public, SameOrigin};
use crate::{
    contracts::auth::{CaptchaProof, EmailCapabilities, EmailProof, EmailSettings},
    models::account::Account,
};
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
    email_proof: Option<EmailProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(origin, username, password, None, captcha, email_proof).await
}

#[post("/api/signup/invitation", origin: SameOrigin)]
pub(crate) async fn signup_with_invitation(
    username: String,
    password: String,
    token: String,
    captcha: Option<CaptchaProof>,
    email_proof: Option<EmailProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(
        origin,
        username,
        password,
        Some(token),
        captcha,
        email_proof,
    )
    .await
}

#[get("/api/auth/email", _public: Public)]
pub(crate) async fn email_capabilities() -> Result<EmailCapabilities, ServerFnError> {
    Ok(crate::server::auth::email::capabilities())
}

#[post("/api/signup/email", _origin: SameOrigin)]
pub(crate) async fn begin_signup_email(
    username: String,
    address: String,
    invitation: Option<String>,
    captcha: Option<CaptchaProof>,
) -> Result<String, ServerFnError> {
    crate::server::auth::email::begin_signup_email(username, address, invitation, captcha).await
}

#[post("/api/auth/forgot-password", _origin: SameOrigin)]
pub(crate) async fn forgot_password(address: String) -> Result<String, ServerFnError> {
    Ok(crate::server::auth::email::forgot_password(address))
}

#[post("/api/auth/reset-password", _origin: SameOrigin)]
pub(crate) async fn reset_password(
    proof: EmailProof,
    new_password: String,
    code: Option<String>,
) -> Result<(), ServerFnError> {
    crate::server::auth::email::reset_password(proof, new_password, code).await
}

#[get("/api/settings/email", session: Member)]
pub(crate) async fn email_settings() -> Result<EmailSettings, ServerFnError> {
    crate::server::auth::email::settings(&session.user().id).await
}

#[post("/api/settings/email/begin", session: MemberMutation)]
pub(crate) async fn begin_email_binding(
    expected_account: String,
    address: String,
) -> Result<String, ServerFnError> {
    crate::server::auth::email::begin_binding(session, expected_account, address).await
}

#[post("/api/settings/email/verify", session: MemberMutation)]
pub(crate) async fn verify_email_binding(
    expected_account: String,
    proof: EmailProof,
    current_password: String,
    code: Option<String>,
) -> Result<String, ServerFnError> {
    crate::server::auth::email::finish_binding(
        session,
        expected_account,
        proof,
        current_password,
        code,
    )
    .await
}

#[post("/api/settings/email/remove", session: MemberMutation)]
pub(crate) async fn remove_email_binding(
    expected_account: String,
    expected_address: String,
    current_password: String,
    code: Option<String>,
) -> Result<(), ServerFnError> {
    crate::server::auth::email::remove_binding(
        session,
        expected_account,
        expected_address,
        current_password,
        code,
    )
    .await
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

#[post("/api/settings/withdraw", session: MemberMutation)]
pub(crate) async fn withdraw(
    expected_account: String,
    current_password: String,
    code: Option<String>,
    confirmed: bool,
) -> Result<(), ServerFnError> {
    crate::server::auth::withdraw(session, expected_account, current_password, code, confirmed)
        .await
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
