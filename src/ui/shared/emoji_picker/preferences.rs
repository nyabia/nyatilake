use std::collections::BTreeSet;

const RECENT_LIMIT: usize = 14;

#[derive(Default)]
pub(super) struct PickerPreferences {
    pub owner: Option<String>,
    pub pins: Vec<String>,
    pub expanded: BTreeSet<String>,
    history: Vec<String>,
}

impl PickerPreferences {
    pub fn load(owner: Option<String>) -> Self {
        Self {
            history: load_emoji(&storage_key("recent", owner.as_deref())),
            pins: load_emoji(&storage_key("pins", owner.as_deref())),
            expanded: load_values(&storage_key("expanded", owner.as_deref())),
            owner,
        }
    }

    pub fn set_expanded(&mut self, key: &str, open: bool) {
        let changed = if open {
            !self.expanded.contains(key) && self.expanded.insert(key.to_owned())
        } else {
            self.expanded.remove(key)
        };
        if changed {
            self.save_expanded();
        }
    }

    pub fn retain_categories(&mut self, valid: impl Fn(&str) -> bool) {
        let before = self.expanded.len();
        self.expanded.retain(|key| valid(key));
        if self.expanded.len() != before {
            self.save_expanded();
        }
    }

    fn save_expanded(&self) {
        save_values(
            &storage_key("expanded", self.owner.as_deref()),
            &self.expanded,
        );
    }

    pub fn recent(&self) -> impl Iterator<Item = &String> {
        self.history
            .iter()
            .filter(move |value| !self.pins.contains(value))
            .take(RECENT_LIMIT)
    }

    pub fn toggle_pin(&mut self, value: String) {
        if let Some(index) = self.pins.iter().position(|item| item == &value) {
            self.pins.remove(index);
        } else {
            self.pins.push(value);
        }
        save_values(&storage_key("pins", self.owner.as_deref()), &self.pins);
    }

    pub fn record(&mut self, value: &str) {
        self.history.retain(|item| item != value);
        self.history.insert(0, value.to_owned());
        // Give pinned uses their own bounded history so they don't displace recents.
        let mut remaining = [RECENT_LIMIT; 2];
        let pins = &self.pins;
        self.history.retain(|item| {
            let budget = &mut remaining[usize::from(pins.contains(item))];
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            true
        });
        save_values(&storage_key("recent", self.owner.as_deref()), &self.history);
    }
}

fn storage_key(kind: &str, owner: Option<&str>) -> String {
    let owner = owner.unwrap_or("guest");
    format!("nyatilake.emoji.{kind}.{owner}")
}

fn load_emoji(key: &str) -> Vec<String> {
    let mut values: Vec<String> = load_values(key);
    values.retain(|value| {
        crate::models::emoji::local_emoji_name(value).is_some()
            || nyatilake_mfm::is_display_emoji(value)
    });
    values
}

fn load_values<T: serde::de::DeserializeOwned + Default>(key: &str) -> T {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(raw) = storage().and_then(|storage| storage.get_item(key).ok().flatten()) {
        return serde_json::from_str(&raw).unwrap_or_default();
    }
    let _ = key;
    T::default()
}

fn save_values(key: &str, values: &impl serde::Serialize) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(storage) = storage() {
        if let Ok(raw) = serde_json::to_string(values) {
            let _ = storage.set_item(key, &raw);
        }
    }
    let _ = (key, values);
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_one_category_preserves_other_open_groups() {
        let mut prefs = PickerPreferences::default();
        for key in ["first", "second", "unicode", "renamed"] {
            prefs.set_expanded(key, true);
        }
        prefs.set_expanded("first", false);
        prefs.set_expanded("second", true);
        prefs.retain_categories(|key| key != "renamed");
        assert_eq!(
            prefs.expanded,
            BTreeSet::from(["second".into(), "unicode".into()])
        );
    }

    #[test]
    fn recent_grid_filters_pins_before_taking_fourteen_without_losing_order() {
        let history: Vec<_> = (0..20).map(|index| format!(":emoji_{index}:")).collect();
        let mut preferences = PickerPreferences {
            pins: history[..3].to_vec(),
            history: history.clone(),
            ..Default::default()
        };
        assert_eq!(
            preferences.recent().collect::<Vec<_>>(),
            history[3..17].iter().collect::<Vec<_>>()
        );
        preferences.toggle_pin(history[0].clone());
        assert_eq!(preferences.recent().next(), history.first());
        assert_eq!(preferences.history, history);
    }

    #[test]
    fn recent_storage_keeps_separate_bounded_pin_history_and_legacy_key() {
        let pins: Vec<_> = (0..20).map(|index| format!(":pin_{index}:")).collect();
        let mut preferences = PickerPreferences {
            pins,
            ..Default::default()
        };
        for index in 0..20 {
            preferences.record(&format!(":pin_{index}:"));
            preferences.record(&format!(":recent_{index}:"));
        }
        assert_eq!(preferences.history.len(), 2 * RECENT_LIMIT);
        assert_eq!(preferences.recent().count(), RECENT_LIMIT);
        preferences.toggle_pin(":pin_19:".to_owned());
        assert_eq!(
            preferences.recent().nth(1).map(String::as_str),
            Some(":pin_19:")
        );
        assert_eq!(
            storage_key("recent", Some("alice")),
            "nyatilake.emoji.recent.alice"
        );
        assert_eq!(
            storage_key("pins", Some("alice")),
            "nyatilake.emoji.pins.alice"
        );
    }
}
