use crate::ui::route_query::search_term;
use dioxus::prelude::*;

#[component]
pub(in crate::ui) fn QuerySearchForm(
    id: &'static str,
    label: String,
    initial: String,
    #[props(default)] placeholder: &'static str,
    #[props(default)] disabled: bool,
    on_submit: EventHandler<String>,
) -> Element {
    let mut draft = use_signal(|| initial);
    rsx! {
        form { class: "search-form", role: "search", onsubmit: move |event| {
            event.prevent_default();
            if !disabled { on_submit.call(search_term(&draft.peek())); }
        },
            label { r#for: id, "{label}" }
            div {
                input { id, r#type: "search", name: "q", value: draft(), placeholder, maxlength: "100", disabled,
                    oninput: move |event| draft.set(event.value()) }
                button { class: "button button-primary", r#type: "submit", disabled, "검색" }
            }
        }
    }
}
