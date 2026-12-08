use crate::extensions::CaptchaProvider;
use serde::{Deserialize, Serialize};

pub(crate) const LOGIN_OTP_REQUIRED: u16 = 428;

pub(crate) const MAX_TOKEN_BYTES: usize = 8192;
pub(crate) const SIGNUP_CAPTCHA_ERROR: &str = "signup_captcha";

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CaptchaProof {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<String>,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
impl CaptchaProof {
    pub(crate) fn external(revision: String, token: String) -> Self {
        Self {
            revision,
            token: Some(token),
            challenge_id: None,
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
