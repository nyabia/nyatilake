use crate::extensions::avatar_decorations::PRESENTATION_KEY;
use dioxus::prelude::*;
use std::collections::BTreeMap;

#[component]
pub(super) fn AvatarDecoration(properties: BTreeMap<String, serde_json::Value>) -> Element {
    let src = properties
        .get(PRESENTATION_KEY)
        .and_then(|value| value.as_str());
    let enabled = crate::ui::cat_display::use_avatar_decorations(src.is_some());
    let mut broken = use_signal(|| None::<String>);
    let Some(src) = src.filter(|src| enabled && broken.read().as_deref() != Some(*src)) else {
        return rsx! {};
    };
    let src = src.to_owned();
    rsx! {
        img { class: "avatar-decoration-image", src: src.clone(), alt: "", loading: "lazy",
            decoding: "async", referrerpolicy: "no-referrer", draggable: "false",
            onmounted: move |event| {
                if let Some(src) = super::failed_image_src(event) { broken.set(Some(src)); }
            },
            onerror: move |_| broken.set(Some(src.clone()))
        }
    }
}
