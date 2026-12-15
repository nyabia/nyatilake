mod cache;
mod groups;
mod pages;
mod preferences;

use super::{hide_popover, ErrorNotice};
use crate::ui::{i18n::Message, AppState};
pub(in crate::ui) use cache::EmojiCatalogCache;
use cache::{load_groups, Load};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use groups::{
    browse_groups, category_footer, has_category, personal_group, scroll_to_group, CategoryAction,
    Choices,
};
use lucide_dioxus::{FaceSlightlySmiling, Pin, X};
use pages::{load_status, SearchResults};
use preferences::PickerPreferences;
use std::rc::Rc;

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
    let mut search_field = use_signal(|| None::<Rc<MountedData>>);
    let owner = use_memo(move || {
        state
            .account
            .read()
            .as_ref()
            .map(|account| account.id.clone())
    });
    let mut preferences = use_signal(|| PickerPreferences::load(owner.peek().clone()));
    let mut editing = use_signal(|| false);
    let mut picked = use_signal(|| false);
    let mut category = use_signal(|| None::<String>);
    let mut scroll_target = use_signal(|| None::<String>);
    let scope = current_scope_id().0;
    let catalog_id = format!("emoji-catalog-{scope}");

    let select_category = use_callback(move |action: CategoryAction| {
        if preferences.peek().owner != *owner.peek() {
            return;
        }
        let key = match action {
            CategoryAction::Toggle(key) if preferences.peek().expanded.contains(&key) => {
                preferences.write().set_expanded(&key, false);
                if category.peek().as_ref() == Some(&key) {
                    category.set(None);
                }
                return;
            }
            CategoryAction::Toggle(key) => key,
            CategoryAction::Navigate(key) => {
                scroll_target.set(Some(key.clone()));
                key
            }
        };
        preferences.write().set_expanded(&key, true);
        category.set(Some(key));
    });
    use_effect(move || {
        if let Some(group) = scroll_target() {
            scroll_to_group(scope, &group);
            scroll_target.set(None);
        }
    });

    let index = use_memo(move || cache.read().groups());
    use_effect(move || {
        let owner = owner();
        if preferences.peek().owner != owner {
            preferences.set(PickerPreferences::load(owner));
            editing.set(false);
            category.set(None);
            scroll_target.set(None);
        }
        // Only the full, successful index can invalidate saved categories.
        if let Some(Load::Ready(local)) = index() {
            let valid = |key: &str| has_category(&local, key);
            preferences.write().retain_categories(valid);
            if category.peek().as_deref().is_some_and(|key| !valid(key)) {
                category.set(None);
            }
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
                }
            }
        });
    });

    let browsing = use_memo(move || query.read().is_empty());
    let generation = use_memo(move || cache.read().generation);
    use_effect(move || {
        generation();
        if browsing() {
            load_groups(cache, false);
        }
    });

    let index = index();
    let local = match &index {
        Some(Load::Ready(groups)) => groups.as_slice(),
        _ => &[],
    };
    let editing_now = editing();
    let pin_edit_label = Message::EmojiPinEdit.text();
    let owner = owner.read();
    let pin_preferences = preferences;
    let preferences = pin_preferences.read();
    let ready = preferences.owner == *owner;
    let search_disabled = disabled || picked();
    let disabled = disabled || !ready || picked();
    let choices = Choices {
        disabled,
        editing_pins: (ready && editing_now).then_some(pin_preferences),
        select,
    };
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
                if !input.read().is_empty() {
                    button { class: "icon-button emoji-search-clear", r#type: "button", disabled: search_disabled,
                        aria_label: Message::EmojiSearchClear.text(), title: Message::EmojiSearchClear.text(),
                        onclick: move |_| {
                            input.set(String::new());
                            query.set(String::new());
                            focus_search_field(search_field);
                        },
                        X {}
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
            if browsing() {
                if ready {
                    {personal_group("emoji-pins", Message::EmojiPins, preferences.pins.iter(), choices)}
                    {personal_group("emoji-recent", Message::EmojiRecent, preferences.recent(), choices)}
                }
                match &index {
                    Some(Load::Ready(_)) if local.is_empty() => rsx! {
                        p { class: "emoji-catalog-status", role: "status", {Message::EmojiCustomEmpty.text()} }
                    },
                    Some(Load::Ready(_)) => rsx! {
                        h2 { class: "emoji-catalog-section-name", {Message::EmojiCustom.text()} }
                    },
                    Some(Load::Failed(message)) => load_status(Some(message), disabled, move |_| load_groups(cache, true)),
                    _ => load_status(None, disabled, move |_| load_groups(cache, true)),
                }
                if ready {
                    {browse_groups(scope, local, &preferences.expanded, select_category, choices)}
                }
            } else {
                SearchResults { key: "{query}", query: query(), choices, search_field }
            }
          }
          if browsing() {
              {category_footer(scope, local, category, select_category)}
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
