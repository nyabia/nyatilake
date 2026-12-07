use serde::{Deserialize, Serialize};

pub const DEFAULT_SOFTWARE_URL: &str = "https://github.com/nyabia/nytailake";
pub const DEFAULT_DISPLAY_TIMEZONE: &str = "UTC";
pub(crate) const DEFAULT_SITE_SHORT_NAME: &str = "NyatiLake";
pub(crate) const SITE_ICON_UPLOAD_LIMIT: usize = 4 * 1024 * 1024;

fn default_software_url() -> String {
    DEFAULT_SOFTWARE_URL.to_owned()
}

fn default_display_timezone() -> String {
    DEFAULT_DISPLAY_TIMEZONE.to_owned()
}

fn default_site_short_name() -> String {
    DEFAULT_SITE_SHORT_NAME.to_owned()
}

pub(crate) fn display_site_short_name(value: Option<String>) -> String {
    value
        .filter(|value| !value.is_empty())
        .unwrap_or_else(default_site_short_name)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteInfo {
    pub name: String,
    /// Local display label, independent of the federated server name.
    #[serde(default = "default_site_short_name")]
    pub short_name: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    pub description: String,
    #[serde(default = "default_software_url")]
    pub software_url: String,
    pub has_rules: bool,
    pub has_terms: bool,
    pub has_privacy: bool,
    #[serde(default)]
    pub registration_open: bool,
    #[serde(default)]
    pub initial_setup: bool,
    #[serde(default = "default_display_timezone")]
    pub display_timezone: String,
}

impl Default for SiteInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            short_name: default_site_short_name(),
            icon_url: None,
            description: String::new(),
            software_url: default_software_url(),
            has_rules: false,
            has_terms: false,
            has_privacy: false,
            registration_open: false,
            initial_setup: false,
            display_timezone: default_display_timezone(),
        }
    }
}

pub const SERVER_RULE_LIMIT: usize = 64;
pub const SERVER_RULE_TEXT_LIMIT: usize = 300;
pub const SERVER_RULE_HINT_LIMIT: usize = 2000;
pub const SERVER_RULE_TOTAL_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRule {
    pub id: String,
    pub text: String,
    pub hint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRules {
    pub introduction: String,
    pub entries: Vec<ServerRule>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSettings {
    pub name: String,
    #[serde(default)]
    pub short_name: Option<String>,
    pub description: String,
    #[serde(default)]
    pub software_url: Option<String>,
    pub rules: String,
    #[serde(default)]
    pub rule_entries: Option<Vec<ServerRule>>,
    pub terms: String,
    pub privacy: String,
    #[serde(default)]
    pub registration_open: Option<bool>,
    pub default_media_quota_bytes: Option<i64>,
    #[serde(default)]
    pub display_timezone: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteSettingsGroup {
    General,
    Policies,
    Storage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyKind {
    Rules,
    Terms,
    Privacy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareMetadata {
    pub title: String,
    pub description: String,
    pub image: String,
}

#[cfg(test)]
mod tests {
    use super::{SiteInfo, SiteSettings, DEFAULT_SOFTWARE_URL};
    use serde_json::{from_value, json};

    #[test]
    fn reads_existing_site_payloads_without_display_overrides() {
        let public = from_value::<SiteInfo>(json!({
            "name": "Lake", "description": "", "has_rules": false,
            "has_terms": false, "has_privacy": false
        }))
        .unwrap();
        assert_eq!(public.software_url, DEFAULT_SOFTWARE_URL);
        assert_eq!(public.short_name, "NyatiLake");
        assert_eq!(public.icon_url, None);
        assert_eq!(SiteInfo::default().software_url, DEFAULT_SOFTWARE_URL);

        let admin = from_value::<SiteSettings>(json!({
            "name": "Lake", "description": "", "rules": "", "terms": "",
            "privacy": "", "default_media_quota_bytes": null
        }))
        .unwrap();
        assert_eq!(admin.software_url, None);
        assert_eq!(admin.short_name, None);
    }
}
