use dioxus::prelude::*;
use lucide_dioxus::ChevronDown;

#[component]
pub fn Disclosure(
    class: String,
    label: String,
    expanded_label: Option<String>,
    children: Element,
) -> Element {
    use dioxus_primitives::collapsible::{Collapsible, CollapsibleContent, CollapsibleTrigger};
    rsx! {
        Collapsible { class: "disclosure {class}", keep_mounted: true,
            CollapsibleTrigger { class: "disclosure-trigger",
                if let Some(expanded_label) = expanded_label {
                    span { class: "disclosure-closed-label", "{label}" }
                    span { class: "disclosure-open-label", "{expanded_label}" }
                } else {
                    span { "{label}" }
                }
                ChevronDown {}
            }
            CollapsibleContent { class: "disclosure-content", {children} }
        }
    }
}

// Direct history URLs must also reveal their content without hydration.
#[component]
pub fn NativeDisclosure(
    class: String,
    trigger_class: Option<String>,
    label: Element,
    children: Element,
) -> Element {
    rsx! {
        details { class,
            summary { class: trigger_class, {label} }
            {children}
        }
    }
}
