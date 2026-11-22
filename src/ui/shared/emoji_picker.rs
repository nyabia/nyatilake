use super::ErrorNotice;
use crate::{
    api,
    models::EmojiPage,
    ui::{i18n::Message, AppState},
};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use lucide_dioxus::FaceSlightlySmiling;
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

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
        div { class: "note-action-popover composer-emoji-popover", id: &id, "popover": "auto",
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
    let cache = use_context::<AppState>().emoji_catalog;
    let mut input = use_signal(String::new);
    let mut query = use_signal(String::new);
    let mut cursors = use_signal(Vec::<String>::new);
    let mut search_field = use_signal(|| None::<Rc<MountedData>>);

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
    rsx! {
        section { class: "emoji-catalog", aria_label: Message::EmojiCatalog.text(),
            input { class: "emoji-search", r#type: "search", aria_label: Message::EmojiSearchLabel.text(),
                placeholder: Message::EmojiSearchPlaceholder.text(), value: input(), maxlength: "102", disabled,
                onmounted: move |event| {
                    search_field.set(Some(event.data()));
                    if focus_search {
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
            match page {
                None | Some(PageState::Loading) => rsx! { p { class: "emoji-catalog-status", role: "status", {Message::EmojiLoading.text()} } },
                Some(PageState::Failed(message)) => rsx! {
                    ErrorNotice { message }
                    button { class: "action-popover-option", r#type: "button", disabled,
                        onclick: move |_| load_page(cache, key.clone(), true), {Message::EmojiRetry.text()} }
                },
                Some(PageState::Ready(page)) => rsx! {
                    if page.names.is_empty() {
                        p { class: "emoji-catalog-status", role: "status",
                            if key.query.is_empty() { {Message::EmojiEmpty.text()} }
                            else { {Message::EmojiNoResults.text()} }
                        }
                    } else {
                        EmojiGroups { page: page.clone(), disabled, popup, on_pick }
                    }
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
                },
            }
        }
    }
}

#[component]
fn EmojiGroups(
    page: Rc<EmojiPage>,
    disabled: bool,
    popup: Option<String>,
    on_pick: EventHandler<String>,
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
    rsx! {
        for (category, names) in groups {
            {let label = category.map(str::to_owned).unwrap_or_else(|| Message::EmojiUncategorized.text());
            rsx! {
                section { key: "{category:?}", class: "emoji-catalog-group", aria_label: &label,
                    h3 { class: "emoji-catalog-group-name", "{label}" }
                    div { class: "emoji-catalog-grid",
                        for name in names {
                            {let shortcode = format!(":{name}:"); rsx! {
                                button { key: "{name}", r#type: "button", disabled, aria_label: &shortcode,
                                    "popovertarget": popup.clone(), "popovertargetaction": popup.as_ref().map(|_| "hide"),
                                    onclick: {
                                        let shortcode = shortcode.clone();
                                        move |_| on_pick.call(shortcode.clone())
                                    },
                                    img { class: "emoji-catalog-image", src: "/emoji-icons/{name}", alt: "", loading: "lazy" }
                                    span { class: "emoji-catalog-code", aria_hidden: "true", "{shortcode}" }
                                }
                            }}
                        }
                    }
                }
            }}
        }
    }
}

fn focus_search_field(field: Signal<Option<Rc<MountedData>>>) {
    if let Some(field) = field.peek().clone() {
        spawn(async move {
            let _ = field.set_focus(true).await;
        });
    }
}
