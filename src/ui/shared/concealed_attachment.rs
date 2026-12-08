use super::Message;
use crate::models::media_blurhash::valid_media_blurhash;
use dioxus::prelude::*;
use lucide_dioxus::{Eye, EyeOff};

#[component]
pub(in crate::ui) fn ConcealedAttachment(
    sensitive: bool,
    #[props(default)] image: bool,
    #[props(default)] revealed: bool,
    #[props(default)] alt: String,
    controls: Option<String>,
    #[props(!optional)] blurhash: Option<String>,
    on_toggle: EventHandler<()>,
) -> Element {
    let label = match (image, revealed, sensitive) {
        (true, true, _) => Message::AttachmentImageHide,
        (true, false, true) => Message::AttachmentImageRevealSensitive,
        (true, false, false) => Message::AttachmentImageReveal,
        (false, true, _) => Message::AttachmentHide,
        (false, false, true) => Message::AttachmentRevealSensitive,
        (false, false, false) => Message::AttachmentReveal,
    }
    .text();
    let control_label = (!alt.is_empty()).then(|| format!("{label} · {alt}"));

    rsx! {
        button {
            class: match (revealed, image) {
                (true, true) => "attachment-visibility-toggle text-button",
                (true, false) => "text-button",
                (false, _) => "attachment-reveal",
            },
            r#type: "button", aria_expanded: revealed, aria_controls: controls, aria_label: control_label,
            "data-sensitive": "{sensitive}", "data-image": "{image}",
            onclick: move |event| { event.stop_propagation(); on_toggle.call(()); },
            if revealed {
                if image { span { aria_hidden: "true", EyeOff {} } }
                "{label}"
            } else {
                if sensitive { AttachmentBlurhash { blurhash } }
                span { class: "attachment-reveal-label",
                    span { aria_hidden: "true", if image { Eye {} } else { EyeOff {} } }
                    "{label}"
                }
            }
        }
    }
}

#[component]
fn AttachmentBlurhash(#[props(!optional)] blurhash: Option<String>) -> Element {
    let Some(hash) = blurhash.filter(|hash| valid_media_blurhash(hash)) else {
        return rsx! {};
    };
    rsx! {
        canvas { key: "{hash}", width: 24, height: 18, aria_hidden: "true",
            onmounted: move |_event: MountedEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                paint(&_event.data(), &hash);
            }
        }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn paint(mounted: &MountedData, hash: &str) {
    use web_sys::{
        wasm_bindgen::{Clamped, JsCast},
        CanvasRenderingContext2d, HtmlCanvasElement, ImageData,
    };
    let Some(element) = mounted.downcast::<web_sys::Element>() else {
        return;
    };
    let Some(canvas) = element.dyn_ref::<HtmlCanvasElement>() else {
        return;
    };
    let Some(ctx) = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|ctx| ctx.dyn_into::<CanvasRenderingContext2d>().ok())
    else {
        return;
    };

    let Ok(rgba) = blurhash::decode(hash, 24, 18, 1.0) else {
        return;
    };
    if let Ok(pixels) = ImageData::new_with_u8_clamped_array(Clamped(&rgba), 24) {
        let _ = ctx.put_image_data(&pixels, 0.0, 0.0);
    }
}
