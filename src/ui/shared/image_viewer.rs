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
    let mut source = use_signal(|| None::<(u32, u32)>);
    let mut auto_read = use_signal(|| true);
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
            auto_read.set(true);
            source.set(None);
            on_step.call(delta);
        }
    });
    let percent = ZOOM[zoom()];
    let reading = auto_read() && source().is_some_and(|(w, h)| u64::from(h) * 2 >= u64::from(w) * 5);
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
            ViewerImage { key: "{index}:{url}", url: url.clone(), alt: alt.clone(), percent, reading, source, on_close }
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
                button { r#type: "button", class: "viewer-scale", aria_label: Message::ImageFit.text(), title: Message::ImageFit.text(),
                    onclick: move |_| { auto_read.set(false); zoom.set(FIT); },
                    if reading && zoom() == FIT { {Message::ImageReadingWidth.text()} }
                    else if zoom() == FIT { {Message::ImageFit.text()} } else { "{percent}%" }
                }
                button { r#type: "button", disabled: zoom() + 1 == ZOOM.len(), aria_label: Message::ImageZoomIn.text(), title: Message::ImageZoomIn.text(), onclick: move |_| resize.call(1), ZoomIn {} }
                a { href: url, target: "_blank", rel: "noopener noreferrer", aria_label: Message::ImageNewTab.text(), title: Message::ImageNewTab.text(), ExternalLink {} span { {Message::ImageNewTab.text()} } }
                button { r#type: "button", autofocus: true, aria_label: Message::ImageClose.text(), title: Message::ImageClose.text(), onclick: move |_| on_close.call(()), X {} span { {Message::ImageClose.text()} } }
            }
        }
    }
}

#[component]
fn ViewerImage(url: String, alt: String, percent: u16, reading: bool, mut source: Signal<Option<(u32, u32)>>, on_close: EventHandler<()>) -> Element {
    let mut failed = use_signal(|| false);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut stage = use_signal(|| None::<web_sys::Element>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut drag = use_signal(|| None::<(i32, i32, f64, f64)>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut image = use_signal(|| None::<web_sys::HtmlImageElement>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let measure = use_callback(move |()| {
        if let Some(img) = image.peek().as_ref() {
            let (w, h) = (img.natural_width(), img.natural_height());
            if w > 0 && h > 0 { source.set(Some((w, h))); }
        }
    });
    let size = f64::from(percent) / 100.0;
    let geometry = source().map(|(w, h)| format!("--source-width:{w}px;--source-ratio:{}", f64::from(w) / f64::from(h))).unwrap_or_default();
    let pan = percent > 100 || reading;
    rsx! {
        div { class: "viewer-stage", style: "--image-zoom:{size};{geometry}", "data-pan": pan, "data-reading": reading,
            onclick: move |_| { if !pan { on_close.call(()); } },
            onmounted: move |_e| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                stage.set(_e.data().downcast::<web_sys::Element>().cloned());
            },
            onpointerdown: move |_e: PointerEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if pan && _e.pointer_type() == "mouse" && _e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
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
            div { class: "viewer-canvas",
                if failed() { p { role: "status", {Message::ImageLoadFailed.text()} } } else {
                    img { class: "attachment-viewer-image", src: url, alt, draggable: "false", decoding: "async", referrerpolicy: "no-referrer",
                        onmounted: move |_event| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            {
                                use web_sys::wasm_bindgen::JsCast;
                                image.set(_event.data().downcast::<web_sys::Element>()
                                    .and_then(|el| el.dyn_ref::<web_sys::HtmlImageElement>()).cloned());
                                measure.call(());
                            }
                        },
                        onload: move |_| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            measure.call(());
                        },
                        onclick: move |event| event.stop_propagation(), onerror: move |_| failed.set(true) }
                }
            }
        }
    }
}
