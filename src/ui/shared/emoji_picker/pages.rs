use super::{
    cache::{load_page, List, Load, PageKey},
    focus_search_field,
    groups::{custom_grid, custom_label, unicode_grid, Choices},
    ErrorNotice, Message,
};
use crate::{
    models::emoji::EmojiPage,
    ui::{
        shared::{grouped_unicode, unicode_matches},
        AppState,
    },
};
use dioxus::prelude::*;
use std::{collections::BTreeMap, rc::Rc};

type SearchField = Signal<Option<Rc<MountedData>>>;

#[component]
pub(super) fn SearchResults(query: String, choices: Choices, search_field: SearchField) -> Element {
    // This component is keyed by the normalized query, not by the changing page or pin state.
    let unicode = use_hook(|| Rc::new(grouped_unicode(unicode_matches(&query))));
    rsx! {
        EmojiPages { list: List::Search(query), choices, search_field, hide_empty: !unicode.is_empty() }
        if !unicode.is_empty() {
            h2 { class: "emoji-catalog-section-name", {Message::EmojiUnicode.text()} }
            for (group, entries) in unicode.iter() {
                section { key: "{group:?}", class: "emoji-catalog-group", aria_label: group.label(),
                    h3 { class: "emoji-catalog-group-name", {group.label()} }
                    {unicode_grid(entries, choices)}
                }
            }
        }
    }
}

#[component]
pub(super) fn EmojiPages(
    list: List,
    choices: Choices,
    search_field: Option<SearchField>,
    #[props(default)] hide_empty: bool,
) -> Element {
    let cache = use_context::<AppState>().emoji_catalog;
    let mut cursors = use_signal(Vec::<String>::new);
    let key = use_memo(use_reactive((&list,), move |(list,)| PageKey {
        list,
        after: cursors.read().last().cloned(),
    }));
    let page = use_memo(move || cache.read().page(&key.read()));
    let missing = use_memo(move || page.read().is_none());
    use_effect(move || {
        missing(); // Reload after eviction or admin invalidation, including an already-mounted search.
        load_page(cache, key(), false);
    });

    let disabled = choices.disabled;
    let retry = move |_| load_page(cache, key(), true);
    let page = match page() {
        Some(Load::Ready(page)) => page,
        Some(Load::Failed(message)) => return load_status(Some(&message), disabled, retry),
        _ => return load_status(None, disabled, retry),
    };
    let searching = matches!(list, List::Search(_));
    let previous = !cursors.read().is_empty();
    rsx! {
        if !page.names.is_empty() {
            if searching {
                h2 { class: "emoji-catalog-section-name", {Message::EmojiCustom.text()} }
                {search_groups(&page, choices)}
            } else {
                {custom_grid(&page.names, choices)}
            }
        } else if !hide_empty {
            p { class: "emoji-catalog-status", role: "status", {Message::EmojiNoResults.text()} }
        }
        if previous || page.next_cursor.is_some() {
            div { class: "emoji-catalog-pages",
                button { class: "action-popover-option", r#type: "button", disabled: disabled || !previous,
                    onclick: move |_| {
                        cursors.write().pop();
                        if let Some(field) = search_field { focus_search_field(field); }
                    }, {Message::EmojiPrevious.text()}
                }
                button { class: "action-popover-option", r#type: "button", disabled: disabled || page.next_cursor.is_none(),
                    onclick: move |_| {
                        if let Some(cursor) = &page.next_cursor {
                            cursors.write().push(cursor.clone());
                            if let Some(field) = search_field { focus_search_field(field); }
                        }
                    }, {Message::EmojiNext.text()}
                }
            }
        }
    }
}

fn search_groups(page: &EmojiPage, choices: Choices) -> Element {
    let mut groups = BTreeMap::<Option<&str>, Vec<&String>>::new();
    for name in &page.names {
        groups
            .entry(page.categories.get(name).map(String::as_str))
            .or_default()
            .push(name);
    }
    let uncategorized = groups.remove(&None);
    let groups = groups
        .into_iter()
        .chain(uncategorized.map(|names| (None, names)));
    rsx! {
        for (category, names) in groups {
            section { key: "{category:?}", class: "emoji-catalog-group", aria_label: custom_label(category),
                h3 { class: "emoji-catalog-group-name", {custom_label(category)} }
                {custom_grid(names, choices)}
            }
        }
    }
}

pub(super) fn load_status(
    message: Option<&str>,
    disabled: bool,
    retry: impl FnMut(MouseEvent) + 'static,
) -> Element {
    match message {
        Some(message) => rsx! {
            ErrorNotice { message: message.to_owned() }
            button { class: "action-popover-option", r#type: "button", disabled, onclick: retry, {Message::EmojiRetry.text()} }
        },
        None => {
            rsx! { p { class: "emoji-catalog-status", role: "status", {Message::EmojiLoading.text()} } }
        }
    }
}
