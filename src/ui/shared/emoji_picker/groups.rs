use super::{cache::List, pages::EmojiPages, Message, PickerPreferences};
use crate::models::emoji::{local_emoji_name, EmojiPickerGroup};
use crate::ui::shared::{emoji::UnicodeEmoji, grouped_unicode, unicode_matches, Twemoji};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronDown, ChevronLeft, ChevronRight};
use std::{collections::BTreeSet, fmt::Write, sync::LazyLock};

static UNICODE: LazyLock<Vec<Section>> = LazyLock::new(|| {
    grouped_unicode(unicode_matches(""))
        .into_iter()
        .map(|(group, entries)| Section {
            key: format!("u-{group:?}"),
            members: Members::Unicode {
                label: group.label(),
                entries,
            },
        })
        .collect()
});

pub(super) struct Section {
    key: String,
    members: Members,
}

enum Members {
    Local(EmojiPickerGroup),
    Unicode {
        label: String,
        entries: Vec<&'static UnicodeEmoji>,
    },
}

pub(super) fn custom_label(category: Option<&str>) -> &str {
    static UNCATEGORIZED: LazyLock<String> = LazyLock::new(|| Message::EmojiUncategorized.text());
    category.unwrap_or(UNCATEGORIZED.as_str())
}

impl Section {
    pub(super) fn custom(group: EmojiPickerGroup) -> Self {
        // Category identity, not its label, sort position, or changeable representative.
        let key = match &group.category {
            Some(category) => {
                let mut key = String::with_capacity(1 + 2 * category.len());
                key.push('c');
                for byte in category.bytes() {
                    write!(key, "{byte:02x}").expect("writing to a String cannot fail");
                }
                key
            }
            None => "n".to_owned(),
        };
        Self {
            key,
            members: Members::Local(group),
        }
    }

    fn label(&self) -> &str {
        match &self.members {
            Members::Local(group) => custom_label(group.category.as_deref()),
            Members::Unicode { label, .. } => label,
        }
    }

    fn icon(&self) -> Element {
        match &self.members {
            Members::Local(group) => rsx! {
                img { src: "/emoji-icons/{group.first_name}", alt: "", loading: "lazy" }
            },
            Members::Unicode { entries, .. } => rsx! {
                Twemoji { emoji: entries[0].emoji.clone(), no_title: true }
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Choices {
    pub disabled: bool,
    pub editing_pins: Option<Signal<PickerPreferences>>,
    pub select: EventHandler<String>,
}

impl Choices {
    fn pressed(&self, value: &str) -> Option<bool> {
        self.editing_pins
            .map(|preferences| preferences.read().pins.iter().any(|pin| pin == value))
    }
}

pub(super) fn personal_group<'a>(
    class: &'static str,
    heading: Message,
    values: impl Iterator<Item = &'a String>,
    choices: Choices,
) -> Element {
    let mut values = values.peekable();
    if values.peek().is_none() {
        return rsx! {};
    }
    let label = heading.text();
    rsx! {
        section { class, aria_label: &label,
            h3 { class: "emoji-catalog-group-name", "{label}" }
            div { class: "emoji-catalog-grid",
                for value in values {
                    EmojiChoice { key: "{value}", value: value.clone(), disabled: choices.disabled,
                        pressed: choices.pressed(value), on_select: choices.select }
                }
            }
        }
    }
}

pub(super) fn custom_grid<'a>(
    names: impl IntoIterator<Item = &'a String>,
    choices: Choices,
) -> Element {
    rsx! {
        div { class: "emoji-catalog-grid",
            for name in names {
                {
                    let value = format!(":{name}:");
                    let pressed = choices.pressed(&value);
                    rsx! { EmojiChoice { key: "{name}", value, disabled: choices.disabled, pressed, on_select: choices.select } }
                }
            }
        }
    }
}

pub(super) fn unicode_grid(entries: &[&UnicodeEmoji], choices: Choices) -> Element {
    rsx! {
        div { class: "emoji-catalog-grid",
            for entry in entries {
                EmojiChoice { key: "{entry.emoji}", value: entry.emoji.clone(), label: entry.name.clone(),
                    disabled: choices.disabled, pressed: choices.pressed(&entry.emoji), on_select: choices.select }
            }
        }
    }
}

pub(super) enum CategoryAction {
    Toggle(String),
    Navigate(String),
}

pub(super) fn has_category(local: &[Section], key: &str) -> bool {
    local
        .iter()
        .chain(UNICODE.iter())
        .any(|group| group.key == key)
}

pub(super) fn browse_groups(
    scope: usize,
    local: &[Section],
    expanded: &BTreeSet<String>,
    select: EventHandler<CategoryAction>,
    choices: Choices,
) -> Element {
    let section = |group: &Section| {
        let open = expanded.contains(&group.key);
        let key = group.key.clone();
        let label = group.label();
        rsx! {
            section { key: "{group.key}", id: group_id(scope, &group.key), class: "emoji-catalog-group", aria_label: label,
                h3 { class: "emoji-catalog-group-name",
                    button { class: "emoji-group-toggle", r#type: "button", aria_expanded: open,
                        onclick: move |_| select.call(CategoryAction::Toggle(key.clone())),
                        "{label}" ChevronDown {}
                    }
                }
                if open {
                    match &group.members {
                        Members::Local(local) => rsx! { EmojiPages { list: List::Category(local.category.clone()), choices } },
                        Members::Unicode { entries, .. } => unicode_grid(entries, choices),
                    }
                }
            }
        }
    };
    rsx! {
        for group in local { {section(group)} }
        h2 { class: "emoji-catalog-section-name", {Message::EmojiUnicode.text()} }
        for group in UNICODE.iter() { {section(group)} }
    }
}

pub(super) fn category_footer(
    scope: usize,
    local: &[Section],
    active: Signal<Option<String>>,
    select: EventHandler<CategoryAction>,
) -> Element {
    let groups = local.iter().chain(UNICODE.iter());
    let active = active.read();
    let index = groups
        .clone()
        .position(|group| Some(group.key.as_str()) == active.as_deref());
    let previous = index
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| groups.clone().nth(i));
    let next = groups.clone().nth(index.map_or(0, |i| i + 1));

    let previous_label = Message::EmojiCategoryPrevious.text();
    let next_label = Message::EmojiCategoryNext.text();
    let navigate = move |key: &str| {
        select.call(CategoryAction::Navigate(key.to_owned()));
        focus_category(scope, key);
    };
    let previous = previous.map(|group| group.key.clone());
    let next = next.map(|group| group.key.clone());
    let left = previous.clone();
    let right = next.clone();
    rsx! {
        footer { class: "emoji-picker-footer", role: "group", aria_label: Message::EmojiCategories.text(),
            onkeydown: move |event: KeyboardEvent| {
                if !event.modifiers().is_empty() || event.is_composing() { return; }
                let group = match event.key() {
                    Key::ArrowLeft => left.as_deref(),
                    Key::ArrowRight => right.as_deref(),
                    _ => return,
                };
                event.prevent_default();
                if let Some(group) = group { navigate(group); }
            },
            button { class: "emoji-category-arrow", r#type: "button", aria_label: &previous_label,
                title: &previous_label, disabled: previous.is_none(),
                onclick: move |_| { if let Some(key) = previous.as_deref() { navigate(key); } },
                ChevronLeft {}
            }
            div { class: "emoji-category-tabs", id: "emoji-category-strip-{scope}",
                onmounted: move |_| {
                    let eval = document::eval(include_str!("strip.js"));
                    let _ = eval.send(format!("emoji-category-strip-{scope}"));
                },
                for group in groups {
                    {
                        let key = group.key.clone();
                        let label = group.label();
                        let id = group_id(scope, &key);
                        rsx! {
                            button { key: "{group.key}", id: category_button_id(scope, &group.key), r#type: "button",
                                title: label, aria_label: label, aria_pressed: active.as_deref() == Some(group.key.as_str()), aria_controls: &id,
                                onclick: move |_| select.call(CategoryAction::Navigate(key.clone())),
                                {group.icon()}
                            }
                        }
                    }
                }
            }
            button { class: "emoji-category-arrow", r#type: "button", aria_label: &next_label,
                title: &next_label, disabled: next.is_none(),
                onclick: move |_| { if let Some(key) = next.as_deref() { navigate(key); } },
                ChevronRight {}
            }
        }
    }
}

fn group_id(scope: usize, key: &str) -> String {
    format!("emoji-group-{scope}-{key}")
}

fn category_button_id(scope: usize, key: &str) -> String {
    format!("emoji-category-{scope}-{key}")
}

fn focus_category(_scope: usize, _key: &str) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use web_sys::{wasm_bindgen::JsCast, HtmlElement};
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        if let Some(button) = document
            .get_element_by_id(&category_button_id(_scope, _key))
            .and_then(|node| node.dyn_into::<HtmlElement>().ok())
        {
            let _ = button.focus();
        }
    }
}

pub(super) fn scroll_to_group(_scope: usize, _key: &str) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let Some(group) = document.get_element_by_id(&group_id(_scope, _key)) else {
            return;
        };
        let Ok(Some(content)) = group.closest(".emoji-catalog-content") else {
            return;
        };
        let offset = group.get_bounding_client_rect().top()
            - content.get_bounding_client_rect().top()
            - f64::from(content.client_top());
        content.set_scroll_top(content.scroll_top() + offset.round() as i32);

        // Heading activation should reveal the corresponding tab without stealing focus.
        let Some(button) = document.get_element_by_id(&category_button_id(_scope, _key)) else {
            return;
        };
        let Some(strip) = button.parent_element() else {
            return;
        };
        let rect = button.get_bounding_client_rect();
        let bounds = strip.get_bounding_client_rect();
        let offset =
            (rect.left() - bounds.left()).min(0.0) + (rect.right() - bounds.right()).max(0.0);
        strip.set_scroll_left(strip.scroll_left() + offset.round() as i32);
    }
}

#[component]
fn EmojiChoice(
    value: String,
    label: Option<String>,
    disabled: bool,
    #[props(!optional)] pressed: Option<bool>,
    on_select: EventHandler<String>,
) -> Element {
    let label = label.as_deref().unwrap_or(&value);
    let local = local_emoji_name(&value);
    rsx! {
        button { r#type: "button", disabled, aria_label: label,
            aria_pressed: pressed.map(|pressed| if pressed { "true" } else { "false" }),
            onclick: {
                let value = value.clone();
                move |_| on_select.call(value.clone())
            },
            if let Some(name) = local {
                img { class: "emoji-catalog-image", src: "/emoji-icons/{name}", alt: "", loading: "lazy" }
            } else {
                Twemoji { emoji: value.clone(), no_title: true }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_targets_survive_representative_changes_and_ambiguous_labels() {
        let target = |scope, category: Option<&str>, first_name: &str| {
            let section = Section::custom(EmojiPickerGroup {
                category: category.map(str::to_owned),
                first_name: first_name.to_owned(),
            });
            group_id(scope, &section.key)
        };
        let label = Message::EmojiUncategorized.text();
        assert_ne!(target(4, None, "a"), target(4, Some(&label), "b"));
        assert_ne!(target(4, Some("a b"), "a"), target(4, Some("a-b"), "b"));
        assert_ne!(
            target(4, Some("고양이"), "a"),
            target(5, Some("고양이"), "a")
        );
        assert_eq!(
            target(4, Some("고양이"), "a"),
            target(4, Some("고양이"), "z")
        );
    }
}
