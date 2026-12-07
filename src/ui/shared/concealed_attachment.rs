use super::Message;
use crate::models::media_blurhash::valid_media_blurhash;
use dioxus::prelude::*;
use lucide_dioxus::EyeOff;

#[component]
pub(in crate::ui) fn ConcealedAttachment(
    sensitive: bool,
    #[props(!optional)] blurhash: Option<String>,
    on_reveal: EventHandler<()>,
) -> Element {
    rsx! {
        button { class: "attachment-reveal", r#type: "button", aria_expanded: false, "data-sensitive": "{sensitive}",
            onclick: move |event| { event.stop_propagation(); on_reveal.call(()); },
            if sensitive { AttachmentBlurhash { blurhash } }
            span { class: "attachment-reveal-label",
                span { aria_hidden: "true", EyeOff {} }
                {if sensitive { Message::AttachmentRevealSensitive } else { Message::AttachmentReveal }.text()}
            }
        }
    }
}

#[component]
pub(super) fn AttachmentBlurhash(#[props(!optional)] blurhash: Option<String>) -> Element {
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
