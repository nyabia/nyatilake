use crate::ui::Route;
use dioxus::prelude::*;
use std::borrow::Cow;

#[component]
pub(in crate::ui) fn SettingsNavigation(
    #[props(into)] title: Cow<'static, str>,
    children: Element,
) -> Element {
    rsx! {
        nav { class: "settings-nav", aria_label: "{title}",
            h1 { class: "settings-nav-title", "{title}" }
            div { class: "settings-nav-links", {children} }
        }
    }
}

#[component]
pub(in crate::ui) fn SettingsNavigationLink(
    to: Route,
    #[props(into)] label: Cow<'static, str>,
    #[props(default)] selected: bool,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
    children: Element,
) -> Element {
    rsx! {
        Link { class: "settings-nav-link", to, aria_current: selected.then_some("page"),
            onclick: move |_| { if let Some(on_navigate) = on_navigate { on_navigate.call(()); } },
            span { class: "settings-nav-icon", aria_hidden: "true", {children} }
            span { "{label}" }
        }
    }
}
