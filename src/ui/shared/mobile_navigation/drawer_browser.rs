use super::{DRAWER_ID, TRIGGER_ID};
use dioxus::prelude::*;
use web_sys::{
    wasm_bindgen::{closure::Closure, JsCast},
    HtmlDialogElement, HtmlElement, Window,
};

fn element<T: JsCast>(id: &str) -> Option<T> {
    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into()
        .ok()
}

fn trigger_visible(trigger: &HtmlElement) -> bool {
    trigger.get_bounding_client_rect().width() > 0.0
}

pub(super) fn show() -> bool {
    let Some(trigger) = element::<HtmlElement>(TRIGGER_ID).filter(trigger_visible) else {
        return false;
    };
    let Some(dialog) = element::<HtmlDialogElement>(DRAWER_ID) else {
        return false;
    };
    // Pointer activation does not focus a button in every browser. Ensure the
    // native dialog remembers the hamburger as its focus restoration target.
    let _ = trigger.focus();
    dialog.show_modal().is_ok()
}

pub(super) fn close() {
    if let Some(dialog) = element::<HtmlDialogElement>(DRAWER_ID) {
        dialog.close();
    }
}

pub(super) fn wrap_tab(backward: bool) -> bool {
    wrap_focus(backward).is_some()
}

fn wrap_focus(backward: bool) -> Option<()> {
    let dialog = element::<HtmlDialogElement>(DRAWER_ID)?;
    let active = dialog.owner_document()?.active_element()?;
    let stops = dialog
        .query_selector_all(
            ":is(a[href],button:not(:disabled)):not([popover]:not(:popover-open) *)",
        )
        .ok()?;
    let first = stops.item(0)?;
    let last = stops.item(stops.length() - 1)?;
    let (boundary, target) = if backward {
        (first, last)
    } else {
        (last, first)
    };
    if !boundary.is_same_node(Some(&active)) {
        return None;
    }
    target.dyn_ref::<HtmlElement>()?.focus().ok()
}

pub(super) fn use_narrow_viewport(mut narrow: Signal<Option<bool>>) {
    let mut listener = use_signal(|| None::<ResizeListener>);
    use_effect(move || {
        let mut measure = move || {
            let current =
                element::<HtmlElement>(TRIGGER_ID).is_some_and(|trigger| trigger_visible(&trigger));
            if *narrow.peek() != Some(current) {
                narrow.set(Some(current));
            }
        };
        measure();
        listener.set(ResizeListener::new(measure));
    });
}

pub(super) fn use_close_on_resize(open: Signal<bool>, close: EventHandler<()>) {
    let mut listener = use_signal(|| None::<ResizeListener>);
    use_effect(move || {
        listener.set(ResizeListener::new(move || {
            if *open.peek()
                && !element::<HtmlElement>(TRIGGER_ID)
                    .is_some_and(|trigger| trigger_visible(&trigger))
            {
                close.call(());
            }
        }));
    });
}

struct ResizeListener(Window, Closure<dyn FnMut()>);

impl ResizeListener {
    fn new(handle: impl FnMut() + 'static) -> Option<Self> {
        let window = web_sys::window()?;
        let callback = Closure::<dyn FnMut()>::new(handle);
        window
            .add_event_listener_with_callback("resize", callback.as_ref().unchecked_ref())
            .ok()?;
        Some(Self(window, callback))
    }
}

impl Drop for ResizeListener {
    fn drop(&mut self) {
        let _ = self
            .0
            .remove_event_listener_with_callback("resize", self.1.as_ref().unchecked_ref());
    }
}
