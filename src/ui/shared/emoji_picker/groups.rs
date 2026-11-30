use super::{EmojiGroup, EmojiPage, Message};
use crate::models::local_emoji_name;
use crate::ui::shared::{emoji::UnicodeEmoji, grouped_unicode, unicode_matches, Twemoji};
use dioxus::prelude::*;
use lucide_dioxus::ChevronDown;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

pub(super) type UnicodeGroup = (EmojiGroup, Vec<&'static UnicodeEmoji>);
static UNICODE_GROUPS: LazyLock<Vec<UnicodeGroup>> =
    LazyLock::new(|| grouped_unicode(unicode_matches("")));

pub(super) type CustomExpansion = BTreeSet<Option<String>>;

pub(super) fn matching_unicode(query: &str) -> Cow<'static, [UnicodeGroup]> {
    if query.is_empty() {
        Cow::Borrowed(UNICODE_GROUPS.as_slice())
    } else {
        Cow::Owned(grouped_unicode(unicode_matches(query)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Choices<'a> {
    pub disabled: bool,
    pub editing_pins: Option<&'a [String]>,
    pub select: EventHandler<String>,
}

impl Choices<'_> {
    fn pressed(&self, value: &str) -> Option<bool> {
        self.editing_pins.map(|pins| pins.iter().any(|pin| pin == value))
    }
}

pub(super) fn personal_group<'a>(
    class: &'static str,
    heading: Message,
    values: impl Iterator<Item = &'a String>,
    choices: Choices<'_>,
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

pub(super) fn custom_groups(
    page: &EmojiPage,
    searching: bool,
    mut expanded: Signal<CustomExpansion>,
    choices: Choices<'_>,
) -> Element {
    let mut groups = BTreeMap::<Option<&str>, Vec<&str>>::new();
    for name in &page.names {
        let category = page.categories.get(name).map(String::as_str);
        groups.entry(category).or_default().push(name);
    }
    let uncategorized = groups.remove(&None);
    let groups = groups
        .into_iter()
        .chain(uncategorized.map(|names| (None, names)));
    let open_groups = expanded.read();
    rsx! {
        for (category_key, names) in groups {
            {
                let label = category_key.map(str::to_owned).unwrap_or_else(|| Message::EmojiUncategorized.text());
                let category = category_key.map(str::to_owned);
                let open = searching || open_groups.contains(&category);
                rsx! {
                    section { key: "{category_key:?}", class: "emoji-catalog-group", aria_label: &label,
                        {group_heading(&label, searching, open, move |_| {
                            let mut groups = expanded.write();
                            if !groups.remove(&category) { groups.insert(category.clone()); }
                        })}
                        if open {
                            div { class: "emoji-catalog-grid",
                                for name in names {
                                    {
                                        let value = format!(":{name}:");
                                        let pressed = choices.pressed(&value);
                                        rsx! {
                                            EmojiChoice { key: "{name}", value, disabled: choices.disabled,
                                                pressed, on_select: choices.select }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn unicode_tabs(
    scope: usize,
    groups: &[UnicodeGroup],
    expanded: Signal<Vec<EmojiGroup>>,
) -> Element {
    let open = expanded.read();
    rsx! {
        div { class: "emoji-category-tabs", role: "group", aria_label: Message::EmojiUnicode.text(),
            for (group, entries) in groups {
                {
                    let group = *group;
                    let id = group_id(scope, group);
                    let label = group.label();
                    rsx! {
                        button { key: "{group:?}", r#type: "button", title: &label, aria_label: &label,
                            aria_expanded: if open.contains(&group) { "true" } else { "false" }, aria_controls: &id,
                            onclick: move |_| {
                                if toggle_unicode(expanded, group) { scroll_to_group(&id); }
                            },
                            Twemoji { emoji: entries[0].emoji.clone() }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn unicode_groups(
    scope: usize,
    groups: &[UnicodeGroup],
    searching: bool,
    expanded: Signal<Vec<EmojiGroup>>,
    choices: Choices<'_>,
) -> Element {
    let open_groups = expanded.read();
    rsx! {
        h2 { class: "emoji-catalog-section-name", {Message::EmojiUnicode.text()} }
        for (group, entries) in groups {
            {
                let group = *group;
                let label = group.label();
                let open = searching || open_groups.contains(&group);
                rsx! {
                    section { key: "{group:?}", id: group_id(scope, group), class: "emoji-catalog-group", aria_label: &label,
                        {group_heading(&label, searching, open, move |_| { toggle_unicode(expanded, group); })}
                        if open {
                            div { class: "emoji-catalog-grid",
                                for entry in entries {
                                    EmojiChoice { key: "{entry.emoji}", value: entry.emoji.clone(), label: entry.name.clone(),
                                        disabled: choices.disabled, pressed: choices.pressed(&entry.emoji), on_select: choices.select }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn group_id(scope: usize, group: EmojiGroup) -> String {
    format!("emoji-group-{scope}-{group:?}")
}

fn toggle_unicode(mut expanded: Signal<Vec<EmojiGroup>>, group: EmojiGroup) -> bool {
    let mut expanded = expanded.write();
    if let Some(index) = expanded.iter().position(|item| *item == group) {
        expanded.remove(index);
        false
    } else {
        expanded.push(group);
        true
    }
}

fn scroll_to_group(id: &str) {
    let eval = document::eval(
        r#"const id = await dioxus.recv();
        requestAnimationFrame(() => {
            const group = document.getElementById(id);
            const popup = group?.closest(":popover-open");
            if (!popup) return;
            const tabs = popup.querySelector(".emoji-category-tabs");
            popup.scrollTop += group.getBoundingClientRect().top - popup.getBoundingClientRect().top
                - popup.clientTop - (tabs?.offsetHeight ?? 0);
        });"#,
    );
    let _ = eval.send(id);
}

fn group_heading(label: &str, searching: bool, open: bool, on_toggle: impl FnMut(MouseEvent) + 'static) -> Element {
    rsx! {
        h3 { class: "emoji-catalog-group-name",
            if searching {
                "{label}"
            } else {
                button { class: "emoji-group-toggle", r#type: "button", onclick: on_toggle,
                    aria_expanded: if open { "true" } else { "false" },
                    "{label}" ChevronDown {}
                }
            }
        }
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
            title: local.is_none().then_some(label),
            onclick: {
                let value = value.clone();
                move |_| on_select.call(value.clone())
            },
            if let Some(name) = local {
                img { class: "emoji-catalog-image", src: "/emoji-icons/{name}", alt: "", loading: "lazy" }
                span { class: "emoji-catalog-code", aria_hidden: "true", "{value}" }
            } else {
                Twemoji { emoji: value.clone() }
            }
        }
    }
}
