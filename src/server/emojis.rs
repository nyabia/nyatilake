mod admin;
pub(super) mod body;
mod catalog;
mod icons;
pub(crate) mod known_remote;
pub(super) mod name;
mod publication;
mod remote_import;
mod storage;

use diesel::sql_types::{Array, Bool, Text};
use serde_json::{json, Value};

pub(crate) use admin::admin_metadata;
pub use admin::{
    admin_list, category_counts, category_members, import, update_categories, update_metadata,
    upload,
};
pub use catalog::{find_matches, list, matching_names, picker_group, picker_groups, registered};
pub(super) use icons::fetch_remote_icon;
pub use icons::{icon, legacy_icon, remote_icon};
pub use publication::object;
pub(super) use publication::{add_note_tags, add_profile_tags, context, published_tag};
pub(crate) use remote_import::from_misskey;
pub(super) use storage::cleanup_objects;
pub use storage::{lock_name, register};

const CATEGORY_MAX_CHARS: usize = 100;

diesel::define_sql_function! {
    fn emoji_alias_matches(aliases: Array<Text>, needle: Text) -> Bool;
}

pub const EMOJI_CONTEXT: &str = "http://joinmastodon.org/ns#";

pub fn tag(name: &str, origin: &str, mime: &str) -> Value {
    json!({"type":"Emoji", "id":format!("{origin}/emojis/{name}"),
        "name":format!(":{name}:"), "icon":{"type":"Image", "mediaType":mime,
        "url":format!("{origin}/emoji-icons/{name}")}})
}

#[derive(serde::Deserialize)]
pub struct IconQuery {
    #[serde(default)]
    badge: Option<String>,
    #[serde(default)]
    r#static: Option<String>,
}
