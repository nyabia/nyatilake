use super::schema::accounts;
use chrono::{DateTime, Utc};
use diesel::{Queryable, Selectable};

pub(super) fn media_url(id: &str) -> String {
    format!("/media/{id}")
}

#[derive(Clone, Queryable, Selectable)]
#[diesel(table_name = accounts)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub bio: String,
    pub password_hash: String,
    pub withdrawn_at: Option<DateTime<Utc>>,
    pub is_admin: bool,
    pub display_mode: String,
    pub media_quota_bytes: Option<i64>,
    pub media_quota_unlimited: bool,
    pub avatar_media_id: Option<String>,
    pub banner_media_id: Option<String>,
    pub host: Option<String>,
    pub is_suspended: bool,
    pub is_bot: bool,
    pub is_cat: bool,
    pub extension_properties: serde_json::Value,
    pub extension_revision: i64,
}

#[derive(Clone, Queryable, Selectable)]
#[diesel(table_name = accounts)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub(super) struct AccountRow {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub bio: String,
    pub is_admin: bool,
    pub avatar_media_id: Option<String>,
    pub banner_media_id: Option<String>,
    pub host: Option<String>,
    pub is_suspended: bool,
    pub is_bot: bool,
    pub is_cat: bool,
    pub extension_properties: serde_json::Value,
    pub extension_revision: i64,
}

impl UserRow {
    pub fn display_mode(&self) -> crate::models::preferences::DisplayMode {
        if self.display_mode == "deck" {
            crate::models::preferences::DisplayMode::Deck
        } else {
            crate::models::preferences::DisplayMode::Single
        }
    }
}

macro_rules! account_projection {
    ($row:ty) => {
        impl $row {
            pub fn account(&self, following: bool) -> crate::models::account::Account {
                crate::models::account::Account {
                    avatar_url: self.avatar_media_id.as_deref().map(media_url),
                    banner_url: self.banner_media_id.as_deref().map(media_url),
                    id: self.id.clone(),
                    username: self.username.clone(),
                    host: self.host.clone(),
                    is_bot: self.is_bot,
                    is_cat: self.is_cat,
                    extension_properties: super::federation::properties::public_projection(
                        &self.extension_properties,
                    ),
                    extension_revision: self.extension_revision,
                    display_name: self.display_name.clone(),
                    name_emojis: Vec::new(),
                    bio: self.bio.clone(),
                    is_admin: self.is_admin,
                    following,
                }
            }
        }
    };
}

account_projection!(UserRow);
account_projection!(AccountRow);
