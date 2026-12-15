use super::{account::Account, feed::FeedKind, note::Visibility};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    #[default]
    Single,
    Deck,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTheme {
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSize {
    VerySmall,
    Small,
    #[default]
    Normal,
    Large,
    VeryLarge,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub theme: ColorTheme,
    #[serde(default)]
    pub font_size: FontSize,
    #[serde(default)]
    pub accent_color: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceFields {
    Theme,
    FontSize,
}

/// Persisted bit assignments; never reuse a retired notice's bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i16)]
pub enum Notice {
    Edit = 1,
    Direct = 1 << 1,
    ReplyScope = 1 << 2,
    BookmarkFolders = 1 << 3,
    SearchScope = 1 << 4,
    Welcome = 1 << 5,
    ProfileFields = 1 << 6,
}

impl Notice {
    pub fn bit(self) -> i16 {
        self as i16
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerSettings {
    #[serde(default)]
    pub follow_locked: bool,
    #[serde(default)]
    pub federation_enabled: bool,
    #[serde(default)]
    pub appearance: Appearance,
    pub account: Account,
    pub display_mode: DisplayMode,
    #[serde(default)]
    pub mobile_primary_feed: FeedKind,
    #[serde(default)]
    pub dismissed_notices: i16,
    pub max_upload_bytes: u64,
    /// `None` means "last used": the composer remembers the viewer's own last
    /// successfully published standalone scope. Fixed choices stay fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_visibility: Option<Visibility>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettings {
    #[serde(flatten)]
    pub viewer: ViewerSettings,
    pub media_used_bytes: i64,
    pub media_quota_bytes: Option<i64>,
}

#[cfg(feature = "server")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSettings {
    pub display_name: String,
    pub bio: String,
    pub display_mode: DisplayMode,
}

#[cfg(test)]
mod tests {
    use super::{Appearance, FeedKind, UserSettings, ViewerSettings, Visibility};
    use serde_json::{from_value, json, to_value};

    #[test]
    fn older_settings_payloads_keep_the_last_used_scope() {
        let settings = from_value::<UserSettings>(json!({
            "account": {"id": "1", "username": "a", "display_name": "a", "bio": "", "is_admin": false, "following": false},
            "display_mode": "single",
            "media_used_bytes": 0,
            "media_quota_bytes": null,
            "max_upload_bytes": 1024
        }))
        .unwrap();
        assert_eq!(settings.viewer.default_visibility, None);
        assert_eq!(settings.viewer.mobile_primary_feed, FeedKind::Home);
        assert_eq!(settings.viewer.appearance, Appearance::default());
        assert_eq!(settings.viewer.dismissed_notices, 0);
        assert!(!settings.viewer.follow_locked);
        assert!(!settings.viewer.federation_enabled);
        assert!(to_value(settings)
            .unwrap()
            .get("default_visibility")
            .is_none());
    }

    #[test]
    fn full_settings_add_only_flat_storage_fields_to_preferences() {
        let full = json!({
            "follow_locked": true,
            "federation_enabled": true,
            "appearance": {},
            "account": {"id": "1", "username": "a", "display_name": "a", "bio": "", "is_admin": false, "following": false},
            "display_mode": "single",
            "media_used_bytes": 7,
            "media_quota_bytes": 1024,
            "max_upload_bytes": 1024,
            "default_visibility": "followers",
            "mobile_primary_feed": "social",
            "dismissed_notices": 2
        });
        let fixed = from_value::<UserSettings>(full).unwrap();
        assert_eq!(fixed.viewer.default_visibility, Some(Visibility::Followers));
        assert_eq!(fixed.viewer.mobile_primary_feed, FeedKind::Social);

        let mut full = to_value(&fixed).unwrap();
        let full = full.as_object_mut().unwrap();
        assert_eq!(full.remove("media_used_bytes"), Some(json!(7)));
        assert_eq!(full.remove("media_quota_bytes"), Some(json!(1024)));
        assert_eq!(full["default_visibility"], "followers");
        assert_eq!(full["mobile_primary_feed"], "social");
        assert_eq!(full["account"]["id"], "1");

        let viewer = to_value(&fixed.viewer).unwrap();
        assert_eq!(&*full, viewer.as_object().unwrap());
        assert_eq!(from_value::<ViewerSettings>(viewer).unwrap(), fixed.viewer);
    }
}
