use crate::ui::route_query::bounded_search_term;
use dioxus::prelude::*;

#[component]
pub(in crate::ui) fn QuerySearchForm(
    id: &'static str,
    label: String,
    initial: String,
    #[props(default)] placeholder: &'static str,
    #[props(default = 100)] max_chars: usize,
    #[props(default)] disabled: bool,
    on_submit: EventHandler<String>,
) -> Element {
    let mut draft = use_signal(|| initial);
    rsx! {
        form { class: "search-form", role: "search", onsubmit: move |event| {
            event.prevent_default();
            if !disabled { on_submit.call(bounded_search_term(&draft.peek(), max_chars)); }
        },
            label { r#for: id, "{label}" }
            div {
                input { id, r#type: "search", name: "q", value: draft(), placeholder, maxlength: "{max_chars}", disabled,
                    oninput: move |event| draft.set(event.value()) }
                button { class: "button button-primary", r#type: "submit", disabled, "검색" }
            }
        }
    }
}
