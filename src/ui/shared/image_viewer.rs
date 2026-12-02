use super::Message;
use dioxus::prelude::*;
use lucide_dioxus::{ChevronLeft, ChevronRight, ExternalLink, X, ZoomIn, ZoomOut};

const ZOOM: [u16; 7] = [50, 75, 100, 150, 200, 300, 400];
const FIT: usize = 2;

#[component]
pub(in crate::ui) fn ImageViewer(
    url: String, alt: String, index: usize, total: usize,
    on_step: EventHandler<isize>, on_close: EventHandler<()>,
) -> Element {
    let mut zoom = use_signal(|| FIT);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let contain_escape = use_hook(|| {
        use web_sys::wasm_bindgen::closure::Closure;
        std::rc::Rc::new(Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(|event: web_sys::KeyboardEvent| {
            // Keep native dialog cancellation; the composer's document listener must not consume the same Escape.
            if event.key() == "Escape" { event.stop_propagation(); }
        }))
    });
    let resize = use_callback(move |delta: isize| {
        let next = zoom.peek().saturating_add_signed(delta).min(ZOOM.len() - 1);
        zoom.set(next);
    });
    let step = use_callback(move |delta: isize| {
        if index.checked_add_signed(delta).is_some_and(|i| i < total) {
            zoom.set(FIT);
            on_step.call(delta);
        }
    });
    let percent = ZOOM[zoom()];
    rsx! {
        dialog { class: "attachment-viewer-backdrop", aria_label: Message::ImageViewer.text(),
            onmounted: move |_event| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(dialog) = _event.data().downcast::<web_sys::Element>()
                        .and_then(|el| el.dyn_ref::<web_sys::HtmlDialogElement>()) {
                        let _ = dialog.add_event_listener_with_callback("keydown", contain_escape.as_ref().as_ref().unchecked_ref());
                        let _ = dialog.show_modal();
                    }
                }
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default(); event.stop_propagation(); on_close.call(());
            },
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event: KeyboardEvent| {
                event.stop_propagation();
                if !event.modifiers().is_empty() { return; }
                match event.key() {
                    Key::ArrowLeft if total > 1 => step.call(-1),
                    Key::ArrowRight if total > 1 => step.call(1),
                    _ => return,
                }
                event.prevent_default();
            },
            ViewerImage { key: "{url}", url: url.clone(), alt: alt.clone(), percent, on_close }
            if total > 1 {
                button { class: "viewer-previous viewer-step", r#type: "button", disabled: index == 0,
                    aria_label: Message::ImagePrevious.text(), title: Message::ImagePrevious.text(),
                    onclick: move |_| step.call(-1), ChevronLeft {} }
                button { class: "viewer-next viewer-step", r#type: "button", disabled: index + 1 >= total,
                    aria_label: Message::ImageNext.text(), title: Message::ImageNext.text(),
                    onclick: move |_| step.call(1), ChevronRight {} }
            }
            if !alt.trim().is_empty() { p { class: "attachment-viewer-caption", dir: "auto", "{alt}" } }
            div { class: "attachment-viewer-actions",
                if total > 1 { span { class: "attachment-viewer-position", role: "status", "{index + 1} / {total}" } }
                button { r#type: "button", disabled: zoom() == 0, aria_label: Message::ImageZoomOut.text(), title: Message::ImageZoomOut.text(), onclick: move |_| resize.call(-1), ZoomOut {} }
                button { r#type: "button", class: "viewer-scale", aria_label: Message::ImageFit.text(), title: Message::ImageFit.text(), onclick: move |_| zoom.set(FIT),
                    if zoom() == FIT { {Message::ImageFit.text()} } else { "{percent}%" }
                }
                button { r#type: "button", disabled: zoom() + 1 == ZOOM.len(), aria_label: Message::ImageZoomIn.text(), title: Message::ImageZoomIn.text(), onclick: move |_| resize.call(1), ZoomIn {} }
                a { href: url, target: "_blank", rel: "noopener noreferrer", aria_label: Message::ImageNewTab.text(), title: Message::ImageNewTab.text(), ExternalLink {} span { {Message::ImageNewTab.text()} } }
                button { r#type: "button", autofocus: true, aria_label: Message::ImageClose.text(), title: Message::ImageClose.text(), onclick: move |_| on_close.call(()), X {} span { {Message::ImageClose.text()} } }
            }
        }
    }
}

#[component]
fn ViewerImage(url: String, alt: String, percent: u16, on_close: EventHandler<()>) -> Element {
    let mut failed = use_signal(|| false);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut stage = use_signal(|| None::<web_sys::Element>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut drag = use_signal(|| None::<(i32, i32, f64, f64)>);
    let size = f64::from(percent) / 100.0;
    rsx! {
        div { class: "viewer-stage", style: "--image-zoom:{size}", "data-pan": percent > 100,
            onmounted: move |_e| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                stage.set(_e.data().downcast::<web_sys::Element>().cloned());
            },
            onpointerdown: move |_e: PointerEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if percent > 100 && _e.pointer_type() == "mouse" && _e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                    if let Some(el) = stage.peek().as_ref() {
                        let p = _e.client_coordinates();
                        let _ = el.set_pointer_capture(_e.pointer_id());
                        drag.set(Some((el.scroll_left(), el.scroll_top(), p.x, p.y)));
                    }
                }
            },
            onpointermove: move |_e: PointerEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let (Some((left, top, x, y)), Some(el)) = (*drag.peek(), stage.peek().as_ref()) {
                    let p = _e.client_coordinates();
                    el.set_scroll_left(left + (x - p.x) as i32);
                    el.set_scroll_top(top + (y - p.y) as i32);
                }
            },
            onlostpointercapture: move |_| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                drag.set(None);
            },
            div { class: "viewer-canvas", onclick: move |_| { if percent <= 100 { on_close.call(()); } },
                if failed() { p { role: "status", {Message::ImageLoadFailed.text()} } } else {
                    img { class: "attachment-viewer-image", src: url, alt, draggable: "false", decoding: "async", referrerpolicy: "no-referrer",
                        onclick: move |event| event.stop_propagation(), onerror: move |_| failed.set(true) }
                }
            }
        }
    }
}
