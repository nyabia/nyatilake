use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CaptchaProvider {
    Recaptcha,
    Hcaptcha,
}

impl CaptchaProvider {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Recaptcha => "reCAPTCHA",
            Self::Hcaptcha => "hCaptcha",
        }
    }
}

#[cfg(feature = "server")]
pub(crate) fn validate(manifest: &super::Manifest) -> anyhow::Result<()> {
    use super::SIGNUP_CAPTCHA;
    anyhow::ensure!(manifest.signup_captcha.is_some() == manifest.grants(SIGNUP_CAPTCHA),
        "signup_captcha and the signup-captcha capability must be declared together");
    if manifest.signup_captcha.is_some() {
        anyhow::ensure!(manifest.capabilities.len() == 1 && manifest.server.is_none()
            && manifest.webapp.is_none() && manifest.federation.properties.is_empty(),
            "signup CAPTCHA packages may only declare a host-owned CAPTCHA provider");
    }
    Ok(())
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn captcha_packages_cannot_supply_code_markup_or_network_destinations() {
        for (raw, provider) in [
            (include_bytes!("../../plugins/recaptcha/manifest.json").as_slice(), CaptchaProvider::Recaptcha),
            (include_bytes!("../../plugins/hcaptcha/manifest.json").as_slice(), CaptchaProvider::Hcaptcha),
        ] {
            assert_eq!(super::super::Manifest::parse(raw).unwrap().signup_captcha, Some(provider));
            let original: serde_json::Value = serde_json::from_slice(raw).unwrap();
            for (field, value) in [
                ("signup_captcha", json!({ "provider": "recaptcha", "verify_url": "https://wrong.example/" })),
                ("signup_captcha", json!("another-provider")),
                ("capabilities", json!([])),
                ("webapp", json!({ "module": "code.wasm" })),
                ("server", json!({ "module": "code.wasm", "run": "inline" })),
                ("federation", json!({ "properties": [{ "on": "Person", "type": "boolean", "iri": "https://example.org/#flag" }] })),
            ] {
                let mut tampered = original.clone();
                tampered[field] = value;
                assert!(super::super::Manifest::parse(&serde_json::to_vec(&tampered).unwrap()).is_err());
            }
        }
    }
}
