use super::{note_attachments::DownloadLink, Message};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronLeft, ChevronRight, ExternalLink, ZoomIn, ZoomOut, X};
use std::rc::Rc;

mod swipe;
use swipe::{Action, Swipe};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser {
    use dioxus::prelude::{EventHandler, Signal, WritableExt};
    use std::{cell::Cell, rc::Rc};
    use web_sys::{
        js_sys::{Array, Math},
        wasm_bindgen::{closure::Closure, JsCast, JsValue},
        Element, Event, FocusOptions, History, HtmlDialogElement, HtmlElement, VisualViewport,
        Window,
    };

    // Keep Dioxus scroll (0–1) and NoteHistory placement/settings (2–7) intact.
    const VIEWER_STATE: u32 = 8;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Open,
        Returning,
        Done,
    }

    pub(super) struct ViewerHistory {
        window: Window,
        history: History,
        token: f64,
        phase: Rc<Cell<Phase>>,
        popstate: Closure<dyn FnMut(Event)>,
    }

    fn state(history: &History) -> Array {
        history
            .state()
            .ok()
            .and_then(|state| state.dyn_into().ok())
            .unwrap_or_default()
    }

    impl ViewerHistory {
        pub(super) fn open(on_close: EventHandler<()>) -> Option<Self> {
            let window = web_sys::window()?;
            let history = window.history().ok()?;
            let url = window.location().href().ok()?;
            let current = state(&history);
            let phase = Rc::new(Cell::new(Phase::Open));

            // A closed viewer can only remain in the browser's forward list.
            // If Forward already visited it, reuse that entry instead of stacking another.
            let existing = current
                .get(VIEWER_STATE)
                .as_f64()
                .filter(|token| *token > 0.0);
            let token = existing.unwrap_or_else(|| 1.0 + Math::random());
            let popstate = {
                let (window, history, phase) = (window.clone(), history.clone(), phase.clone());
                Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                    let destination = state(&history).get(VIEWER_STATE).as_f64();
                    if destination == Some(token) || phase.replace(Phase::Done) == Phase::Done {
                        return;
                    }

                    if destination == Some(-token)
                        && window.location().href().ok().as_deref() == Some(url.as_str())
                    {
                        // This exact pair is a modal dismissal, not a route/scroll/focus restoration.
                        event.stop_immediate_propagation();
                    }
                    on_close.call(());
                })
            };
            window
                .add_event_listener_with_callback_and_bool(
                    "popstate",
                    popstate.as_ref().unchecked_ref(),
                    true,
                )
                .ok()?;
            let entry = Self {
                window,
                history,
                token,
                phase,
                popstate,
            };

            if existing.is_none() {
                entry.push(current).ok()?;
            }
            Some(entry)
        }

        fn push(&self, current: Array) -> Result<(), JsValue> {
            current.set(0, self.window.scroll_x()?.into());
            current.set(1, self.window.scroll_y()?.into());
            // Tie the unchanged page to the one entry above it, even for same-URL routes.
            current.set(VIEWER_STATE, (-self.token).into());
            self.history.replace_state_with_url(&current, "", None)?;
            current.set(VIEWER_STATE, self.token.into());
            self.history.push_state_with_url(&current, "", None)
        }

        pub(super) fn request_back(&self) -> bool {
            if self.phase.get() != Phase::Open {
                return true;
            }
            if state(&self.history).get(VIEWER_STATE).as_f64() != Some(self.token)
                || self.history.back().is_err()
            {
                return false;
            }
            self.phase.set(Phase::Returning);
            true
        }
    }

    impl Drop for ViewerHistory {
        fn drop(&mut self) {
            let _ = self.window.remove_event_listener_with_callback_and_bool(
                "popstate",
                self.popstate.as_ref().unchecked_ref(),
                true,
            );
            // An owner can disappear (for example when an attachment is removed).
            // Never go back if the router has moved on, or while Back is pending.
            self.request_back();
        }
    }

    pub(super) fn focus_without_scroll(element: &Element) {
        if let Some(element) = element.dyn_ref::<HtmlElement>() {
            let options = FocusOptions::new();
            options.set_prevent_scroll(true);
            let _ = element.focus_with_options(&options);
        }
    }

    pub(super) fn keep_step_focus(dialog: &HtmlDialogElement, next: usize, total: usize) {
        let disabling = if next == 0 {
            Some(".viewer-previous")
        } else if next + 1 == total {
            Some(".viewer-next")
        } else {
            None
        };
        let active = dialog
            .owner_document()
            .and_then(|document| document.active_element());
        let loses_focus = active.as_ref().is_none_or(|active| {
            !dialog.contains(Some(active))
                || active
                    .matches(".viewer-stage, .viewer-stage *")
                    .unwrap_or(false)
                || disabling.is_some_and(|selector| active.matches(selector).unwrap_or(false))
        });
        if !loses_focus {
            return;
        }

        // Move focus before the current step button is disabled or the keyed stage is replaced.
        if let Ok(Some(close)) = dialog.query_selector("button[autofocus]") {
            focus_without_scroll(&close);
        }
    }

    pub(super) struct ViewportZoom {
        viewport: VisualViewport,
        resize: Closure<dyn FnMut(Event)>,
    }

    impl ViewportZoom {
        pub(super) fn watch(mut zoomed: Signal<bool>) -> Option<Rc<Self>> {
            let viewport = web_sys::window()?.visual_viewport()?;
            zoomed.set(viewport.scale() > 1.01);
            let measured = viewport.clone();
            let resize =
                Closure::<dyn FnMut(Event)>::new(move |_| zoomed.set(measured.scale() > 1.01));
            viewport
                .add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref())
                .ok()?;
            Some(Rc::new(Self { viewport, resize }))
        }
    }

    impl Drop for ViewportZoom {
        fn drop(&mut self) {
            let _ = self.viewport.remove_event_listener_with_callback(
                "resize",
                self.resize.as_ref().unchecked_ref(),
            );
        }
    }
}

pub(in crate::ui) fn focus_image_opener(opener: Rc<MountedData>) {
    spawn(async move {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            gloo_timers::future::TimeoutFuture::new(0).await;
            if let Some(button) = opener.downcast::<web_sys::Element>() {
                browser::focus_without_scroll(button);
            }
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        let _ = opener.set_focus(true).await;
    });
}

const ZOOM: [u16; 7] = [50, 75, 100, 150, 200, 300, 400];
const FIT: usize = 2;

#[component]
pub(in crate::ui) fn ImageViewer(
    url: String,
    alt: String,
    index: usize,
    total: usize,
    #[props(default)] download_url: Option<String>,
    #[props(default)] preview_url: Option<String>,
    on_step: EventHandler<isize>,
    on_close: EventHandler<()>,
) -> Element {
    let mut zoom = use_signal(|| FIT);
    let mut source = use_signal(|| None::<(u32, u32)>);
    let mut auto_read = use_signal(|| true);
    let mut swipe = use_signal(Swipe::default);
    let viewport_zoomed = use_signal(|| false);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let _viewport_zoom = use_hook(|| browser::ViewportZoom::watch(viewport_zoomed));
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let contain_dialog_keys = use_hook(|| {
        use web_sys::wasm_bindgen::closure::Closure;
        std::rc::Rc::new(Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            |event: web_sys::KeyboardEvent| {
                // Ancestor focus traps and document Escape handlers must not override this native modal.
                if matches!(event.key().as_str(), "Tab" | "Escape") {
                    event.stop_propagation();
                }
            },
        ))
    });
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let history = use_hook(|| Rc::new(std::cell::RefCell::new(None::<browser::ViewerHistory>)));
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mounted_history = {
        let cleanup = history.clone();
        use_drop(move || drop(cleanup.borrow_mut().take()));
        history.clone()
    };
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut dialog_node = use_signal(|| None::<web_sys::HtmlDialogElement>);
    let close = use_callback(move |()| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if history
            .borrow()
            .as_ref()
            .is_some_and(browser::ViewerHistory::request_back)
        {
            return;
        }
        on_close.call(());
    });

    let resize = use_callback(move |delta: isize| {
        let next = zoom.peek().saturating_add_signed(delta).min(ZOOM.len() - 1);
        swipe.write().interrupt();
        zoom.set(next);
    });
    let step = use_callback(move |delta: isize| {
        if let Some(_next) = index.checked_add_signed(delta).filter(|&next| next < total) {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            if let Some(dialog) = dialog_node.peek().as_ref() {
                browser::keep_step_focus(dialog, _next, total);
            }

            swipe.write().interrupt();
            zoom.set(FIT);
            auto_read.set(true);
            source.set(None);
            on_step.call(delta);
        }
    });
    let percent = ZOOM[zoom()];
    let reading =
        auto_read() && source().is_some_and(|(w, h)| u64::from(h) * 2 >= u64::from(w) * 5);
    rsx! {
        dialog { class: "attachment-viewer-backdrop", aria_label: Message::ImageViewer.text(),
            onmounted: move |_event| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(dialog) = _event.data().downcast::<web_sys::Element>()
                        .and_then(|el| el.dyn_ref::<web_sys::HtmlDialogElement>()) {
                        dialog_node.set(Some(dialog.clone()));
                        let _ = dialog.add_event_listener_with_callback("keydown", contain_dialog_keys.as_ref().as_ref().unchecked_ref());
                        if dialog.show_modal().is_ok() && mounted_history.borrow().is_none() {
                            *mounted_history.borrow_mut() = browser::ViewerHistory::open(on_close);
                        }
                    }
                }
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default(); event.stop_propagation(); close.call(());
            },
            onclick: move |event| event.stop_propagation(),
            onpointerdown: move |event: PointerEvent| {
                if !event.is_primary() && event.pointer_type() == "touch" {
                    swipe.write().interrupt();
                }
            },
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
            ViewerImage { key: "{index}:{url}", url: url.clone(), preview_url: preview_url.filter(|preview| !preview.is_empty() && preview != &url), alt: alt.clone(), percent, reading, source, swipe,
                previous: index > 0, next: index + 1 < total,
                viewport_zoomed: viewport_zoomed(), on_close: close, on_step: step }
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
                if let Some(download_url) = download_url {
                    DownloadLink { key: "{index}", direct: download_url == url, href: download_url, {Message::ImageDownload.text()} }
                }
                a { href: url, target: "_blank", rel: "noopener noreferrer", aria_label: Message::ImageNewTab.text(), title: Message::ImageNewTab.text(), ExternalLink {} span { {Message::ImageNewTab.text()} } }
                button { r#type: "button", autofocus: true, aria_label: Message::ImageClose.text(), title: Message::ImageClose.text(), onclick: move |_| close.call(()), X {} span { {Message::ImageClose.text()} } }
            }
        }
    }
}

#[component]
fn ViewerImage(
    url: String,
    preview_url: Option<String>,
    alt: String,
    percent: u16,
    reading: bool,
    mut source: Signal<Option<(u32, u32)>>,
    mut swipe: Signal<Swipe>,
    previous: bool,
    next: bool,
    viewport_zoomed: bool,
    on_close: EventHandler<()>,
    on_step: EventHandler<isize>,
) -> Element {
    let mut failed = use_signal(|| false);
    let mut ready = use_signal(|| false);
    let mut preview_failed = use_signal(|| false);
    let preview_size = use_signal(|| None::<(u32, u32)>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut preview_size = preview_size;
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut preview_image = use_signal(|| None::<web_sys::HtmlImageElement>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let measure_preview = use_callback(move |()| {
        if let Some(img) = preview_image.peek().as_ref() {
            let (w, h) = (img.natural_width(), img.natural_height());
            if w > 0 && h > 0 {
                preview_size.set(Some((w, h)));
            } else if img.complete() {
                preview_failed.set(true);
            }
        }
    });
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut stage = use_signal(|| None::<web_sys::Element>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut drag = use_signal(|| None::<(i32, i32, i32, f64, f64)>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut image = use_signal(|| None::<web_sys::HtmlImageElement>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let measure = use_callback(move |()| {
        if let Some(img) = image.peek().as_ref() {
            let (w, h) = (img.natural_width(), img.natural_height());
            if img.complete() {
                if w > 0 && h > 0 {
                    source.set(Some((w, h)));
                    let decoded = img.decode();
                    spawn(async move {
                        let _ = web_sys::js_sys::futures::JsFuture::from(decoded).await;
                        ready.set(true);
                    });
                } else {
                    failed.set(true);
                }
            }
        }
    });
    let size = f64::from(percent) / 100.0;
    let has_preview = preview_url.is_some();
    let geometry = source()
        .or(preview_size())
        .map(|(w, h)| {
            format!(
                "--source-width:{w}px;--source-ratio:{}",
                f64::from(w) / f64::from(h)
            )
        })
        .unwrap_or_default();
    let pan = percent > 100 || reading;
    let swiping = !pan && !viewport_zoomed;
    let (dx, dy) = if swiping {
        swipe.read().offset(previous, next)
    } else {
        (0.0, 0.0)
    };
    let dragging = dx != 0.0 || dy != 0.0;
    rsx! {
        div { class: "viewer-stage", style: "--image-zoom:{size};{geometry}", "data-pan": pan, "data-reading": reading, "data-swipe": swiping,
            onclick: move |_| { if swiping && !swipe.peek().suppress_click { on_close.call(()); } },
            onmounted: move |_e| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                stage.set(_e.data().downcast::<web_sys::Element>().cloned());
            },
            onpointerdown: move |_e: PointerEvent| {
                if !_e.is_primary() || _e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) {
                    return;
                }
                let p = _e.client_coordinates();
                if swiping {
                    // Capture on the original target so a click on the image is not a backdrop click.
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    {
                        use dioxus::web::WebEventExt;
                        use web_sys::wasm_bindgen::JsCast;
                        if let Some(target) = _e.data().try_as_web_event().and_then(|e| e.target())
                            .and_then(|target| target.dyn_into::<web_sys::Element>().ok()) {
                            let _ = target.set_pointer_capture(_e.pointer_id());
                        }
                    }
                    swipe.write().start(_e.pointer_id(), p.x, p.y);
                } else {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    if pan && _e.pointer_type() == "mouse" {
                        if let Some(el) = stage.peek().as_ref() {
                            let _ = el.set_pointer_capture(_e.pointer_id());
                            drag.set(Some((_e.pointer_id(), el.scroll_left(), el.scroll_top(), p.x, p.y)));
                        }
                    }
                }
            },
            onpointermove: move |_e: PointerEvent| {
                if swiping && swipe.peek().tracking(_e.pointer_id()) {
                    let p = _e.client_coordinates();
                    swipe.write().track(_e.pointer_id(), p.x, p.y);
                }
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let (Some((_, left, top, x, y)), Some(el)) = (drag.peek().filter(|d| d.0 == _e.pointer_id()), stage.peek().as_ref()) {
                    let p = _e.client_coordinates();
                    el.set_scroll_left(left + (x - p.x) as i32);
                    el.set_scroll_top(top + (y - p.y) as i32);
                }
            },
            onpointerup: move |event: PointerEvent| {
                if !swiping {
                    swipe.write().cancel(event.pointer_id());
                    return;
                }
                let p = event.client_coordinates();
                let action = swipe.write().finish(event.pointer_id(), p.x, p.y);
                match action {
                    Some(Action::Close) => on_close.call(()),
                    Some(Action::Step(delta)) => on_step.call(delta),
                    None => {}
                }
            },
            onpointercancel: move |event: PointerEvent| swipe.write().cancel(event.pointer_id()),
            onlostpointercapture: move |event: PointerEvent| {
                swipe.write().cancel(event.pointer_id());
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if drag.peek().is_some_and(|d| d.0 == event.pointer_id()) { drag.set(None); }
            },
            div { class: "viewer-canvas", "data-dragging": dragging,
                style: "transform:translate3d({dx}px,{dy}px,0)",
                if let Some(preview) = preview_url.filter(|_| !ready() && !preview_failed()) {
                    img { class: "attachment-viewer-image viewer-preview", src: preview, alt: alt.clone(),
                        draggable: "false", decoding: "async", referrerpolicy: "no-referrer", "fetchpriority": "high",
                        onmounted: move |_event| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            {
                                use web_sys::wasm_bindgen::JsCast;
                                preview_image.set(_event.data().downcast::<web_sys::Element>()
                                    .and_then(|el| el.dyn_ref::<web_sys::HtmlImageElement>()).cloned());
                                measure_preview.call(());
                            }
                        },
                        onload: move |_| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            measure_preview.call(());
                        },
                        onclick: move |event| event.stop_propagation(),
                        onerror: move |_| preview_failed.set(true)
                    }
                }
                if failed() {
                    p { class: "viewer-load-status", role: "status", {Message::ImageLoadFailed.text()} }
                } else {
                    img { class: "attachment-viewer-image viewer-full", "data-pending": !ready(), src: url, alt, draggable: "false", decoding: "async", referrerpolicy: "no-referrer", "fetchpriority": if has_preview { "auto" } else { "high" },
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
                            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                            ready.set(true);
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            measure.call(());
                        },
                        onclick: move |event| event.stop_propagation(), onerror: move |_| failed.set(true) }
                    if !ready() {
                        p { class: "viewer-load-status", role: "status", {Message::ImageLoading.text()} }
                    }
                }
            }
        }
    }
}
