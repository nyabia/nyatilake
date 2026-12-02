use super::{EmojiGroup, EmojiPage, Message};
use crate::models::local_emoji_name;
use crate::ui::shared::{emoji::UnicodeEmoji, grouped_unicode, unicode_matches, Twemoji};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronDown, ChevronLeft, ChevronRight};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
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

#[component]
pub(super) fn UnicodeCategoryFooter(
    scope: usize,
    active: Option<EmojiGroup>,
    on_select: EventHandler<EmojiGroup>,
) -> Element {
    let groups = UNICODE_GROUPS.as_slice();
    let index = active.and_then(|active| groups.iter().position(|(group, _)| *group == active));
    let previous = index
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| groups.get(index))
        .map(|(group, _)| *group);
    let next = groups.get(index.map_or(0, |index| index + 1)).map(|(group, _)| *group);
    let previous_label = Message::EmojiCategoryPrevious.text();
    let next_label = Message::EmojiCategoryNext.text();
    let mut footer = use_signal(|| None::<Rc<MountedData>>);
    let mut swipe = use_signal(|| None::<CategorySwipe>);

    let navigate = move |group| {
        on_select.call(group);
        focus_category(scope, group);
    };
    rsx! {
        footer { class: "emoji-picker-footer", role: "group", aria_label: Message::EmojiUnicode.text(),
            onmounted: move |event| footer.set(Some(event.data())),
            onpointerdown: move |event: PointerEvent| {
                if event.is_primary() && event.pointer_type() == "touch" && !super::desktop_picker_autofocus() {
                    let point = event.client_coordinates();
                    swipe.set(Some(CategorySwipe { pointer: event.pointer_id(), x: point.x, y: point.y, captured: false }));
                }
            },
            onpointermove: move |event: PointerEvent| {
                let Some(start) = *swipe.peek() else { return; };
                if start.pointer != event.pointer_id() || start.captured || start.horizontal_offset(&event, 14.0).is_none() {
                    return;
                }
                if footer.peek().as_deref().is_some_and(|footer| capture_swipe(footer, start.pointer)) {
                    swipe.set(Some(CategorySwipe { captured: true, ..start }));
                }
            },
            onpointerup: move |event: PointerEvent| {
                if swipe.peek().is_none_or(|start| start.pointer != event.pointer_id()) { return; }
                let Some(start) = swipe.write().take() else { return; };
                if !start.captured { return; }
                let Some(dx) = start.horizontal_offset(&event, 36.0) else { return; };
                if let Some(group) = if dx < 0.0 { next } else { previous } {
                    on_select.call(group);
                }
            },
            onpointercancel: move |event: PointerEvent| {
                if swipe.peek().is_some_and(|start| start.pointer == event.pointer_id()) {
                    swipe.set(None);
                }
            },
            onkeydown: move |event: KeyboardEvent| {
                if !event.modifiers().is_empty() || event.is_composing() { return; }
                let group = match event.key() {
                    Key::ArrowLeft => previous,
                    Key::ArrowRight => next,
                    _ => return,
                };
                event.prevent_default();
                if let Some(group) = group { navigate(group); }
            },
            button { class: "emoji-category-arrow", r#type: "button", aria_label: &previous_label,
                title: &previous_label, disabled: previous.is_none(),
                onclick: move |_| { if let Some(group) = previous { navigate(group); } },
                ChevronLeft {}
            }
            div { class: "emoji-category-tabs",
                for (group, entries) in groups {
                    {
                        let group = *group;
                        let id = group_id(scope, group);
                        let label = group.label();
                        rsx! {
                            button { key: "{group:?}", id: category_button_id(scope, group), r#type: "button",
                                title: &label, aria_label: &label, aria_pressed: active == Some(group), aria_controls: &id,
                                onclick: move |_| on_select.call(group),
                                Twemoji { emoji: entries[0].emoji.clone() }
                            }
                        }
                    }
                }
            }
            button { class: "emoji-category-arrow", r#type: "button", aria_label: &next_label,
                title: &next_label, disabled: next.is_none(),
                onclick: move |_| { if let Some(group) = next { navigate(group); } },
                ChevronRight {}
            }
        }
    }
}

#[derive(Clone, Copy)]
struct CategorySwipe {
    pointer: i32,
    x: f64,
    y: f64,
    captured: bool,
}

impl CategorySwipe {
    fn horizontal_offset(self, event: &PointerEvent, threshold: f64) -> Option<f64> {
        let point = event.client_coordinates();
        let dx = point.x - self.x;
        let dy = point.y - self.y;
        (dx.abs() >= threshold && dx.abs() > 1.5 * dy.abs()).then_some(dx)
    }
}

fn capture_swipe(_footer: &MountedData, _pointer: i32) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        // Retarget the resulting click to the footer only after it becomes a swipe.
        _footer
            .downcast::<web_sys::Element>()
            .is_some_and(|footer| footer.set_pointer_capture(_pointer).is_ok())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    false
}

pub(super) fn unicode_groups(
    scope: usize,
    groups: &[UnicodeGroup],
    searching: bool,
    mut category: Signal<Option<EmojiGroup>>,
    on_category: EventHandler<EmojiGroup>,
    choices: Choices<'_>,
) -> Element {
    let active = category();
    rsx! {
        h2 { class: "emoji-catalog-section-name", {Message::EmojiUnicode.text()} }
        for (group, entries) in groups {
            {
                let group = *group;
                let label = group.label();
                let open = searching || active == Some(group);
                rsx! {
                    section { key: "{group:?}", id: group_id(scope, group), class: "emoji-catalog-group", aria_label: &label,
                        {group_heading(&label, searching, open, move |_| {
                            if open {
                                category.set(None);
                            } else {
                                on_category.call(group);
                            }
                        })}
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

fn category_button_id(scope: usize, group: EmojiGroup) -> String {
    format!("emoji-category-{scope}-{group:?}")
}

fn focus_category(_scope: usize, _group: EmojiGroup) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use web_sys::{wasm_bindgen::JsCast, HtmlElement};
        let Some(document) = web_sys::window().and_then(|window| window.document()) else { return; };
        if let Some(button) = document.get_element_by_id(&category_button_id(_scope, _group))
            .and_then(|node| node.dyn_into::<HtmlElement>().ok())
        {
            let _ = button.focus();
        }
    }
}

pub(super) fn scroll_to_group(_scope: usize, _group: EmojiGroup) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else { return; };
        let Some(group) = document.get_element_by_id(&group_id(_scope, _group)) else { return; };
        let Ok(Some(content)) = group.closest(".emoji-catalog-content") else { return; };
        let offset = group.get_bounding_client_rect().top() - content.get_bounding_client_rect().top()
            - f64::from(content.client_top());
        content.set_scroll_top(content.scroll_top() + offset.round() as i32);
    }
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
