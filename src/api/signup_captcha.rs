use crate::extensions::CaptchaProvider;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_TOKEN_BYTES: usize = 8192;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SignupCaptcha {
    Off,
    Required {
        provider: CaptchaProvider,
        origin: String,
        revision: String,
    },
    LocalQuiz {
        revision: String,
        challenge_id: String,
        questions: Vec<QuizQuestion>,
        remaining_refreshes: u16,
        consumed: bool,
    },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct QuizQuestion {
    pub prompt: String,
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CaptchaProof {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<String>>,
}

impl CaptchaProof {
    pub(crate) fn external(revision: String, token: String) -> Self {
        Self {
            revision,
            token: Some(token),
            challenge_id: None,
            answers: None,
        }
    }

    pub(crate) fn quiz<T: ToString>(
        revision: String,
        challenge_id: String,
        answers: Vec<T>,
    ) -> Self {
        Self {
            revision,
            token: None,
            challenge_id: Some(challenge_id),
            answers: Some(
                answers
                    .into_iter()
                    .map(|answer| answer.to_string())
                    .collect(),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProviderPackage {
    pub id: String,
    pub digest: String,
    pub provider: CaptchaProvider,
    pub enabled: bool,
    pub secret_ready: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CaptchaSelection {
    pub package_id: String,
    pub package_digest: String,
    pub site_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AdminCaptcha {
    pub revision: String,
    pub selection: Option<CaptchaSelection>,
    pub packages: Vec<ProviderPackage>,
    pub widget_origin: Option<String>,
    pub ready: bool,
}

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
