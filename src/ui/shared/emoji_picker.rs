mod groups;
mod preferences;

use super::{emoji::EmojiGroup, hide_popover, ErrorNotice};
use crate::{
    api,
    models::EmojiPage,
    ui::{i18n::Message, AppState},
};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use groups::{
    custom_groups, matching_unicode, personal_group, scroll_to_group, unicode_groups, Choices,
    CustomExpansion, UnicodeCategoryFooter,
};
use lucide_dioxus::{FaceSlightlySmiling, Pin};
use preferences::PickerPreferences;
use std::{collections::HashMap, rc::Rc};

const MAX_CACHED_PAGES: usize = 64;
const PAGE_TTL_MS: f64 = 30_000.0;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct PageKey {
    query: String,
    after: Option<String>,
}

#[derive(Clone)]
enum PageState {
    Loading,
    Ready(Rc<EmojiPage>),
    Failed(String),
}

struct CachedPage {
    value: PageState,
    request: u64,
    loaded_at: f64,
}

#[derive(Default)]
pub(in crate::ui) struct EmojiCatalogCache {
    pages: HashMap<PageKey, CachedPage>,
    request: u64,
}

impl EmojiCatalogCache {
    pub(in crate::ui) fn invalidate(&mut self) {
        self.pages.clear();
    }
}

pub(in crate::ui) fn popover_open(event: ToggleEvent) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;
        event
            .data()
            .try_as_web_event()
            .and_then(|event| event.dyn_into::<web_sys::ToggleEvent>().ok())
            .is_some_and(|event| event.new_state() == "open")
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = event;
        false
    }
}

#[component]
pub(in crate::ui) fn ComposerEmojiPicker(disabled: bool, on_pick: EventHandler<String>) -> Element {
    let mut open = use_signal(|| false);
    let id = format!("composer-emoji-{}", current_scope_id().0);
    let label = Message::EmojiInsert.text();
    rsx! {
        button { class: "icon-button composer-emoji-trigger", r#type: "button", disabled,
            "popovertarget": &id,
            aria_label: &label, aria_controls: &id, aria_expanded: open(), title: &label,
            FaceSlightlySmiling {}
        }
        div { class: "note-action-popover emoji-picker-popover composer-emoji-popover", id: &id, "popover": "auto",
            onmounted: {
                let id = id.clone();
                move |_| mount_composer_popover(&id)
            },
            ontoggle: move |event| open.set(popover_open(event)),
            if open() {
                EmojiCatalog { popup: id.clone(), disabled, on_pick, focus_search: true }
            }
        }
    }
}

pub(in crate::ui) fn mount_composer_popover(id: &str) {
    // The enclosing dialog intercepts Tab and Escape before delegated Dioxus events.
    let eval = document::eval(
        r#"const popup = document.getElementById(await dioxus.recv());
        popup?.addEventListener("keydown", event => {
            if (event.key === "Tab") event.stopPropagation();
            if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                popup.hidePopover();
            }
        });"#,
    );
    let _ = eval.send(id);
}

fn now_ms() -> f64 {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        web_sys::js_sys::Date::now()
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        0.0
    }
}

fn load_page(mut cache: Signal<EmojiCatalogCache>, key: PageKey, refresh: bool) {
    if cache.peek().pages.get(&key).is_some_and(|entry| {
        matches!(entry.value, PageState::Loading)
            || (!refresh && now_ms() - entry.loaded_at < PAGE_TTL_MS)
    }) {
        return;
    }

    let request = {
        let mut data = cache.write();
        if !data.pages.contains_key(&key) && data.pages.len() >= MAX_CACHED_PAGES {
            let first = PageKey::default();
            let oldest = data
                .pages
                .iter()
                .filter(|(key, _)| **key != first)
                .min_by_key(|(_, entry)| entry.request)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                data.pages.remove(&oldest);
            }
        }
        data.request += 1;
        let request = data.request;
        data.pages.insert(
            key.clone(),
            CachedPage {
                value: PageState::Loading,
                request,
                loaded_at: 0.0,
            },
        );
        request
    };

    dioxus::core::spawn_forever(async move {
        let query = (!key.query.is_empty()).then(|| key.query.clone());
        let value = match api::local_emojis(key.after.clone(), query).await {
            Ok(page) => PageState::Ready(Rc::new(page)),
            Err(err) => PageState::Failed(err.to_string()),
        };
        if let Some(entry) = cache
            .write()
            .pages
            .get_mut(&key)
            .filter(|entry| entry.request == request)
        {
            entry.value = value;
            entry.loaded_at = now_ms();
        }
    });
}

#[component]
pub(in crate::ui) fn EmojiCatalog(
    disabled: bool,
    on_pick: EventHandler<String>,
    popup: Option<String>,
    #[props(default)] focus_search: bool,
) -> Element {
    let state = use_context::<AppState>();
    let cache = state.emoji_catalog;
    let mut input = use_signal(String::new);
    let mut query = use_signal(String::new);
    let mut cursors = use_signal(Vec::<String>::new);
    let mut search_field = use_signal(|| None::<Rc<MountedData>>);
    let owner = use_memo(move || state.account.read().as_ref().map(|account| account.id.clone()));
    let mut preferences = use_signal(|| PickerPreferences::load(owner.peek().clone()));
    let mut editing = use_signal(|| false);
    let mut picked = use_signal(|| false);
    let mut category = use_signal(|| None::<EmojiGroup>);
    let mut scroll_target = use_signal(|| None::<EmojiGroup>);
    let open_custom = use_signal(CustomExpansion::new);
    let scope = current_scope_id().0;
    let catalog_id = format!("emoji-catalog-{scope}");

    let select_category = use_callback(move |group| {
        category.set(Some(group));
        scroll_target.set(Some(group));
    });
    use_effect(move || {
        if let Some(group) = scroll_target() {
            scroll_to_group(scope, group);
            scroll_target.set(None);
        }
    });

    use_effect(move || {
        let owner = owner();
        if preferences.peek().owner != owner {
            preferences.set(PickerPreferences::load(owner));
            editing.set(false);
        }
    });

    let select = use_callback(move |value: String| {
        if *picked.peek() {
            return;
        }
        let owner = owner.peek();
        let mut preferences = preferences.write();
        if preferences.owner != *owner {
            return;
        }
        if *editing.peek() {
            preferences.toggle_pin(value);
            return;
        }

        picked.set(true);
        preferences.record(&value);
        drop(preferences);
        if let Some(id) = popup.as_deref() {
            hide_popover(id);
        }
        on_pick.call(value);
    });

    use_effect(move || {
        let value = input();
        spawn(async move {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            gloo_timers::future::TimeoutFuture::new(120).await;
            if *input.peek() == value {
                let next = value.trim().trim_matches(':').trim().to_ascii_lowercase();
                if *query.peek() != next {
                    query.set(next);
                    cursors.write().clear();
                }
            }
        });
    });

    let key = PageKey {
        query: query(),
        after: cursors.read().last().cloned(),
    };

    use_effect(move || {
        load_page(
            cache,
            PageKey {
                query: query(),
                after: cursors.read().last().cloned(),
            },
            false,
        );
    });

    let page = cache
        .read()
        .pages
        .get(&key)
        .map(|entry| entry.value.clone());
    let query_value = query();
    let searching = !query_value.is_empty();
    let groups = matching_unicode(&query_value);
    let has_unicode = !groups.is_empty();
    let editing_now = editing();
    let pin_edit_label = Message::EmojiPinEdit.text();
    let owner = owner.read();
    let preferences = preferences.read();
    let ready = preferences.owner == *owner;
    let search_disabled = disabled || picked();
    let disabled = disabled || !ready || picked();
    let choices = Choices {
        disabled,
        editing_pins: (ready && editing_now).then_some(preferences.pins.as_slice()),
        select,
    };
    let no_results = searching && !has_unicode
        && matches!(&page, Some(PageState::Ready(page)) if page.names.is_empty());
    rsx! {
        section { class: "emoji-catalog", id: &catalog_id, aria_label: Message::EmojiPicker.text(),
            onmounted: { let catalog_id = catalog_id.clone(); move |_| {
                let eval = document::eval(include_str!("emoji_picker/hover.js"));
                let _ = eval.send(&catalog_id);
            } },
            span { class: "emoji-picker-info", popover: "manual", aria_hidden: "true" }
            div { class: "emoji-search-row",
                input { class: "emoji-search", r#type: "search", aria_label: Message::EmojiPickerSearchLabel.text(),
                    placeholder: Message::EmojiPickerSearchPlaceholder.text(), value: input(), maxlength: "102",
                    disabled: search_disabled,
                    onmounted: move |event| {
                        search_field.set(Some(event.data()));
                        if focus_search && desktop_picker_autofocus() {
                            focus_search_field(search_field);
                        }
                    },
                    oninput: move |event| input.set(event.value()),
                    onkeydown: move |event| {
                        if event.key() == Key::Enter {
                            event.prevent_default();
                        }
                    }
                }
                button { class: "icon-button emoji-pin-toggle", r#type: "button", disabled,
                    aria_label: &pin_edit_label, title: &pin_edit_label,
                    aria_pressed: if editing_now { "true" } else { "false" },
                    onclick: move |_| { editing.toggle(); },
                    Pin {}
                }
            }
          div { class: "emoji-catalog-content",
            if editing_now {
                p { class: "emoji-pin-hint", role: "status", {Message::EmojiPinHint.text()} }
            }
            if !searching {
                if ready {
                    {personal_group("emoji-pins", Message::EmojiPins, preferences.pins.iter(), choices)}
                    {personal_group("emoji-recent", Message::EmojiRecent, preferences.recent(), choices)}
                }
            }
            if !no_results {
                match page {
                    None | Some(PageState::Loading) => rsx! {
                        p { class: "emoji-catalog-status", role: "status", {Message::EmojiLoading.text()} }
                    },
                    Some(PageState::Failed(message)) => rsx! {
                        ErrorNotice { message }
                        button { class: "action-popover-option", r#type: "button", disabled,
                            onclick: move |_| load_page(cache, key.clone(), true), {Message::EmojiRetry.text()} }
                    },
                    Some(PageState::Ready(page)) => rsx! {
                        if !page.names.is_empty() {
                            h2 { class: "emoji-catalog-section-name", {Message::EmojiCustom.text()} }
                            {custom_groups(&page, searching, open_custom, choices)}
                            if key.after.is_some() || page.next_cursor.is_some() {
                                div { class: "emoji-catalog-pages",
                                    button { class: "action-popover-option", r#type: "button", disabled: disabled || key.after.is_none(),
                                        onclick: move |_| {
                                            cursors.write().pop();
                                            focus_search_field(search_field);
                                        }, {Message::EmojiPrevious.text()} }
                                    button { class: "action-popover-option", r#type: "button", disabled: disabled || page.next_cursor.is_none(),
                                        onclick: {
                                            let next = page.next_cursor.clone();
                                            move |_| {
                                                if let Some(cursor) = next.clone() {
                                                    cursors.write().push(cursor);
                                                    focus_search_field(search_field);
                                                }
                                            }
                                        }, {Message::EmojiNext.text()} }
                                }
                            }
                        } else if query_value.is_empty() {
                            p { class: "emoji-catalog-status", role: "status", {Message::EmojiCustomEmpty.text()} }
                        }
                    },
                }
            } else {
                p { class: "emoji-catalog-status", role: "status", {Message::EmojiNoResults.text()} }
            }
            if has_unicode {
                {unicode_groups(scope, &groups, searching, category, select_category, choices)}
            }
          }
          if !searching && has_unicode {
              UnicodeCategoryFooter { scope, active: category(), on_select: select_category }
          }
        }
    }
}

fn desktop_picker_autofocus() -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        // Use the app's mobile layout cutoff, and exclude wide touch devices too.
        web_sys::window()
            .and_then(|window| {
                window
                    .match_media("(width > 47.5em) and (hover: hover) and (pointer: fine)")
                    .ok()
                    .flatten()
            })
            .is_some_and(|query| query.matches())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    false
}

fn focus_search_field(field: Signal<Option<Rc<MountedData>>>) {
    if let Some(field) = field.peek().clone() {
        spawn(async move {
            let _ = field.set_focus(true).await;
        });
    }
}
