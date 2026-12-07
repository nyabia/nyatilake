use crate::{contracts::auth::CaptchaProof, models::account::Account};
use dioxus::prelude::*;

#[get("/api/session")]
pub async fn current_account() -> Result<Option<Account>, ServerFnError> {
    crate::server::auth::current_account().await
}

#[post("/api/signup")]
pub(crate) async fn signup(
    username: String,
    password: String,
    captcha: Option<CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(username, password, None, captcha).await
}

#[post("/api/signup/invitation")]
pub(crate) async fn signup_with_invitation(
    username: String,
    password: String,
    token: String,
    captcha: Option<CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(username, password, Some(token), captcha).await
}

#[post("/api/login")]
pub async fn login(
    username: String,
    password: String,
    code: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::login(username, password, code).await
}

#[post("/api/logout")]
pub async fn logout() -> Result<(), ServerFnError> {
    crate::server::auth::logout().await
}

#[post("/api/settings/password")]
pub async fn change_password(
    current_password: String,
    new_password: String,
) -> Result<(), ServerFnError> {
    crate::server::auth::change_password(current_password, new_password).await
}

#[get("/api/settings/authenticator")]
pub async fn authenticator_enabled() -> Result<bool, ServerFnError> {
    crate::server::auth::authenticator_enabled().await
}

#[post("/api/settings/authenticator/begin")]
pub async fn begin_authenticator(current_password: String) -> Result<String, ServerFnError> {
    crate::server::auth::begin_authenticator(current_password).await
}

#[post("/api/settings/authenticator/enable")]
pub async fn enable_authenticator(code: String) -> Result<(), ServerFnError> {
    crate::server::auth::enable_authenticator(code).await
}

#[post("/api/settings/authenticator/disable")]
pub async fn disable_authenticator(
    current_password: String,
    code: String,
) -> Result<(), ServerFnError> {
    crate::server::auth::disable_authenticator(current_password, code).await
}
