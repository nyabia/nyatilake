use crate::contracts::auth::{AdminCaptcha, CaptchaProof, CaptchaSelection, SignupCaptcha};
use dioxus::prelude::*;

#[get("/api/signup/captcha")]
pub(crate) async fn signup_captcha() -> Result<SignupCaptcha, ServerFnError> {
    crate::server::signup_captcha::public_config().await
}

#[post("/api/signup/captcha/redraw")]
pub(crate) async fn redraw_signup_quiz(
    challenge_id: String,
) -> Result<SignupCaptcha, ServerFnError> {
    crate::server::auth::require_same_origin()?;
    crate::server::signup_captcha::redraw_quiz(challenge_id).await
}

#[post("/api/signup/captcha/verify")]
pub(crate) async fn verify_signup_quiz(
    revision: String,
    challenge_id: String,
    answers: Vec<String>,
) -> Result<CaptchaProof, ServerFnError> {
    crate::server::auth::require_same_origin()?;
    crate::server::signup_captcha::verify_quiz(&revision, &challenge_id, &answers).await
}

#[get("/api/admin/extensions/signup-captcha")]
pub(crate) async fn admin_captcha() -> Result<AdminCaptcha, ServerFnError> {
    use crate::server::{auth, signup_captcha};
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    signup_captcha::admin_config().await
}

#[post("/api/admin/extensions/signup-captcha")]
pub(crate) async fn update_captcha(
    revision: String,
    selection: Option<CaptchaSelection>,
) -> Result<(), ServerFnError> {
    use crate::server::{auth, signup_captcha};
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    signup_captcha::update_config(&revision, selection.as_ref()).await
}
