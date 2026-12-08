use crate::contracts::auth::{AdminCaptcha, CaptchaProof, CaptchaSelection, SignupCaptcha};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation, Public, SameOrigin};
use dioxus::prelude::*;

#[get("/api/signup/captcha", _: Public)]
pub(crate) async fn signup_captcha() -> Result<SignupCaptcha, ServerFnError> {
    crate::server::signup_captcha::public_config().await
}

#[post("/api/signup/captcha/redraw", _: SameOrigin)]
pub(crate) async fn redraw_signup_quiz(
    challenge_id: String,
) -> Result<SignupCaptcha, ServerFnError> {
    crate::server::signup_captcha::redraw_quiz(challenge_id).await
}

#[post("/api/signup/captcha/verify", _: SameOrigin)]
pub(crate) async fn verify_signup_quiz(
    revision: String,
    challenge_id: String,
    answers: Vec<String>,
) -> Result<CaptchaProof, ServerFnError> {
    crate::server::signup_captcha::verify_quiz(&revision, &challenge_id, &answers).await
}

#[get("/api/admin/extensions/signup-captcha", _: Admin)]
pub(crate) async fn admin_captcha() -> Result<AdminCaptcha, ServerFnError> {
    use crate::server::signup_captcha;
    signup_captcha::admin_config().await
}

#[post("/api/admin/extensions/signup-captcha", _: AdminMutation)]
pub(crate) async fn update_captcha(
    revision: String,
    selection: Option<CaptchaSelection>,
) -> Result<(), ServerFnError> {
    use crate::server::signup_captcha;
    signup_captcha::update_config(&revision, selection.as_ref()).await
}
