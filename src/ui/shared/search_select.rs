use super::Message;
use dioxus::prelude::*;
use lucide_dioxus::Check;

const RESULT_LIMIT: usize = 12;

#[component]
pub(in crate::ui) fn SearchSelect(
    #[props(into)] id: String,
    #[props(into)] label: String,
    #[props(into)] described_by: String,
    #[props(into)] placeholder: String,
    value: String,
    disabled: bool,
    search: Callback<(String, usize), Vec<String>>,
    on_select: Callback<String>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut active = use_signal(|| None::<usize>);
    let list_id = format!("{id}-list");
    let current_id = format!("{id}-current");
    let results = use_memo(move || {
        if open() {
            search.call((query(), RESULT_LIMIT))
        } else {
            Vec::new()
        }
    });
    let begin = use_callback(move |()| {
        if !open() {
            query.set(String::new());
            open.set(true);
        }
    });
    let close = use_callback(move |()| {
        open.set(false);
        active.set(None);
    });
    let pick = use_callback(move |choice: String| {
        on_select.call(choice);
        close.call(());
    });

    let scroll_id = list_id.clone();
    use_effect(move || {
        if let Some(index) = active() {
            let eval = document::eval("document.getElementById(await dioxus.recv())?.scrollIntoView({block:'nearest', inline:'nearest'})");
            let _ = eval.send(format!("{scroll_id}-{index}"));
        }
    });

    let expanded = open();
    let displayed = if expanded { query() } else { value.clone() };
    let previous = value.clone();
    let options = results.read();
    let highlighted = active().filter(|&index| index < options.len());
    let descriptions = if expanded {
        format!("{described_by} {current_id}")
    } else {
        described_by
    };
    rsx! {
        div { class: "search-select",
            input { id, r#type: "text", role: "combobox", autocomplete: "off", spellcheck: "false",
                aria_autocomplete: "list", aria_expanded: expanded, aria_controls: expanded.then_some(&list_id),
                aria_activedescendant: highlighted.map(|index| format!("{list_id}-{index}")),
                aria_describedby: descriptions, value: displayed, placeholder, disabled,
                onfocus: move |_| begin.call(()),
                onclick: move |_| begin.call(()),
                onblur: move |_| close.call(()),
                oninput: move |event| {
                    event.stop_propagation();
                    let mut text = event.value();
                    if !open() && text.starts_with(&previous) {
                        text.replace_range(..previous.len(), "");
                    }
                    query.set(text);
                    active.set(None);
                    open.set(true);
                },
                onkeydown: move |event| {
                    if event.is_composing() || !event.modifiers().is_empty() { return; }
                    match event.key() {
                        Key::ArrowDown | Key::ArrowUp => {
                            let len = if open() { results.peek().len() }
                                else { search.call((String::new(), RESULT_LIMIT)).len() };
                            begin.call(());
                            if len > 0 {
                                let last = len - 1;
                                let next = match (event.key(), active()) {
                                    (Key::ArrowDown, Some(index)) => (index + 1).min(last),
                                    (Key::ArrowDown, None) => 0,
                                    (_, Some(index)) => index.saturating_sub(1),
                                    (_, None) => last,
                                };
                                active.set(Some(next));
                            }
                        }
                        Key::Enter if open() => {
                            let choice = {
                                let results = results.peek();
                                active().and_then(|index| results.get(index))
                                    .or_else(|| results.first().filter(|_| results.len() == 1))
                                    .or_else(|| {
                                        let text = query.peek();
                                        results.iter().find(|option| option.eq_ignore_ascii_case(text.trim()))
                                    }).cloned()
                            };
                            if let Some(choice) = choice { pick.call(choice); }
                        }
                        Key::Enter => begin.call(()),
                        Key::Escape if open() => close.call(()),
                        _ => return,
                    }
                    event.prevent_default();
                    event.stop_propagation();
                },
            }
            if expanded {
                div { class: "search-select-popup",
                    p { id: &current_id, class: "search-select-status",
                        {Message::SearchSelectCurrent.text()} " " strong { "{value}" }
                    }
                    ul { id: &list_id, class: "search-select-options", role: "listbox", aria_label: &label,
                        for (index, option) in options.iter().enumerate() {
                            { let choice = option.clone(); let selected = option == &value;
                            rsx! {
                                li { key: "{option}", id: "{list_id}-{index}", role: "option",
                                    aria_selected: highlighted.map_or(selected, |active| active == index),
                                    "data-highlighted": highlighted == Some(index),
                                    onpointerdown: move |event| event.prevent_default(),
                                    onclick: move |_| pick.call(choice.clone()),
                                    span { "{option}" }
                                    if selected { span { aria_hidden: "true", Check {} } }
                                }
                            }}
                        }
                    }
                    if options.is_empty() {
                        p { class: "search-select-status", role: "status", {Message::SearchSelectEmpty.text()} }
                    }
                }
            }
        }
    }
}
