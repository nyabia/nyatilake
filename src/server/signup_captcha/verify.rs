use super::{auth, unavailable, CaptchaProvider, CAPTCHA_REQUIRED};
use chrono::{DateTime, Duration as Age, Utc};
use dioxus::prelude::ServerFnError;
use serde::Deserialize;
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

use crate::api::signup_captcha::MAX_TOKEN_BYTES;
const MAX_RESPONSE_BYTES: usize = 8192;
const BURST: Duration = Duration::from_secs(12);
const REQUEST_COST: Duration = Duration::from_secs(1);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(5);
static ATTEMPTS: LazyLock<Mutex<Budget>> =
    LazyLock::new(|| Mutex::new(Budget::new(Instant::now())));
static IN_FLIGHT: Semaphore = Semaphore::const_new(4);
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(2))
        .timeout(TOTAL_TIMEOUT)
        .build()
        .ok()
});

struct Budget {
    credit: Duration,
    updated: Instant,
}

impl Budget {
    fn new(now: Instant) -> Self {
        Self {
            credit: BURST,
            updated: now,
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        self.credit = (self.credit + now.saturating_duration_since(self.updated)).min(BURST);
        self.updated = now;
        if self.credit < REQUEST_COST {
            return false;
        }
        self.credit -= REQUEST_COST;
        true
    }
}

fn too_busy() -> ServerFnError {
    auth::error(
        429,
        "가입 확인 요청이 많습니다. 잠시 후 다시 시도해 주세요.",
    )
}

fn rejected() -> ServerFnError {
    auth::error(403, CAPTCHA_REQUIRED)
}

fn client() -> Result<&'static reqwest::Client, ServerFnError> {
    CLIENT.as_ref().ok_or_else(unavailable)
}

#[derive(Deserialize)]
struct ProviderResponse {
    success: bool,
    challenge_ts: Option<DateTime<Utc>>,
    hostname: Option<String>,
    #[serde(default, rename = "error-codes")]
    error_codes: Vec<String>,
    score: Option<f32>,
    action: Option<String>,
}

impl ProviderResponse {
    fn accepted(&self, provider: CaptchaProvider, hostname: &str, now: DateTime<Utc>) -> bool {
        self.success
            && self.error_codes.is_empty()
            && self
                .hostname
                .as_ref()
                .is_some_and(|found| found.eq_ignore_ascii_case(hostname))
            && self.challenge_ts.is_some_and(|issued| {
                (-Age::seconds(10)..=Age::seconds(120)).contains(&(now - issued))
            })
            && (provider != CaptchaProvider::Recaptcha
                || self.score.is_none() && self.action.is_none())
    }
}

pub(super) async fn verify(
    provider: CaptchaProvider,
    secret: &str,
    site_key: &str,
    hostname: &str,
    token: &str,
) -> Result<(), ServerFnError> {
    if token.is_empty()
        || token.len() > MAX_TOKEN_BYTES
        || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(rejected());
    }
    let _permit = IN_FLIGHT.try_acquire().map_err(|_| too_busy())?;
    if !ATTEMPTS
        .lock()
        .map_err(|_| unavailable())?
        .take(Instant::now())
    {
        return Err(too_busy());
    }
    let common = [("secret", secret), ("response", token)];
    let request = match provider {
        CaptchaProvider::Recaptcha => client()?
            .post("https://www.google.com/recaptcha/api/siteverify")
            .form(&common),
        CaptchaProvider::Hcaptcha => client()?
            .post("https://api.hcaptcha.com/siteverify")
            .form(&[common[0], common[1], ("sitekey", site_key)]),
        CaptchaProvider::LocalQuiz => return Err(unavailable()),
    };
    // Do not propagate upstream errors: they can include request or response data.
    let mut response = request.send().await.map_err(|_| unavailable())?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err(unavailable());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
            return Err(unavailable());
        }
        body.extend_from_slice(&chunk);
    }
    let answer: ProviderResponse = serde_json::from_slice(&body).map_err(|_| unavailable())?;
    if answer.accepted(provider, hostname, Utc::now()) {
        Ok(())
    } else {
        Err(rejected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_providers_require_fresh_success_for_the_exact_widget_hostname() {
        let now = "2026-12-04T12:00:00Z".parse().unwrap();
        let valid = json!({"success": true, "challenge_ts": "2026-12-04T11:59:00Z", "hostname": "widgets.example"});
        for provider in [CaptchaProvider::Recaptcha, CaptchaProvider::Hcaptcha] {
            let accepts = |value| {
                serde_json::from_value::<ProviderResponse>(value)
                    .is_ok_and(|response| response.accepted(provider, "widgets.example", now))
            };
            assert!(accepts(valid.clone()));
            for (field, invalid) in [
                ("success", json!(false)),
                ("hostname", json!("widgets.example.evil.test")),
                ("hostname", json!("not-provided")),
                ("hostname", json!(null)),
                ("challenge_ts", json!("2026-12-04T11:57:59Z")),
                ("challenge_ts", json!("2026-12-04T12:00:11Z")),
                ("challenge_ts", json!(null)),
                ("error-codes", json!(["timeout-or-duplicate"])),
            ] {
                let mut invalid_response = valid.clone();
                invalid_response[field] = invalid;
                assert!(
                    !accepts(invalid_response),
                    "{provider:?} accepted an invalid {field}"
                );
            }
        }
        let mut v3 = valid;
        v3["score"] = json!(0.9);
        v3["action"] = json!("submit");
        let response: ProviderResponse = serde_json::from_value(v3).unwrap();
        assert!(!response.accepted(CaptchaProvider::Recaptcha, "widgets.example", now));
    }

    #[test]
    fn quota_bounds_sequential_attempts_as_well_as_concurrent_attempts() {
        let now = Instant::now();
        let mut budget = Budget::new(now);
        for _ in 0..12 {
            assert!(budget.take(now));
        }
        assert!(!budget.take(now + Duration::from_millis(999)));
        assert!(budget.take(now + Duration::from_secs(1)));
        assert!(!budget.take(now + Duration::from_secs(1)));
    }
}
