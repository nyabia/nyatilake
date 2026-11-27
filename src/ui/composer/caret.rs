use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct CaretAnchor {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) line_height: f64,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn textarea(editor: &MountedData) -> Option<&web_sys::HtmlTextAreaElement> {
    use web_sys::wasm_bindgen::JsCast;
    editor.downcast::<web_sys::Element>()?.dyn_ref()
}

pub(super) fn caret_anchor_at_selection(_editor: &MountedData) -> Option<CaretAnchor> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let editor = textarea(_editor)?;
        let caret = editor.selection_start().ok()??;
        caret_anchor(_editor, caret)
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    None
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn caret_anchor(editor: &MountedData, caret: u32) -> Option<CaretAnchor> {
    use web_sys::wasm_bindgen::JsCast;

    let textarea = textarea(editor)?;
    let value = textarea.value();
    let byte = utf16_to_byte(&value, caret)?;
    let window = web_sys::window()?;
    let document = window.document()?;
    let mirror = document
        .create_element("div")
        .ok()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()?;
    let style = mirror.style();
    let computed = window.get_computed_style(textarea).ok()??;

    for property in [
        "box-sizing",
        "overflow-x",
        "overflow-y",
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
        "border-top-style",
        "border-right-style",
        "border-bottom-style",
        "border-left-style",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "font-family",
        "font-size",
        "font-weight",
        "font-style",
        "font-variant",
        "font-stretch",
        "line-height",
        "letter-spacing",
        "word-spacing",
        "text-align",
        "text-indent",
        "text-transform",
        "text-decoration",
        "direction",
        "tab-size",
        "white-space",
        "overflow-wrap",
        "word-break",
        "word-wrap",
    ] {
        if let Ok(value) = computed.get_property_value(property) {
            let _ = style.set_property(property, &value);
        }
    }

    let _ = style.set_property("position", "absolute");
    let _ = style.set_property("top", "0");
    let _ = style.set_property("left", "-9999px");
    let _ = style.set_property("visibility", "hidden");
    let _ = style.set_property("pointer-events", "none");
    let _ = style.set_property("overflow", "hidden");
    let _ = style.set_property("box-sizing", "border-box");
    let border_px = |property: &str| {
        computed
            .get_property_value(property)
            .ok()
            .and_then(|value| value.trim_end_matches("px").parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let mirror_width = textarea.client_width() as f64
        + border_px("border-left-width")
        + border_px("border-right-width");
    let _ = style.set_property("width", &format!("{mirror_width}px"));
    let _ = style.set_property("height", "auto");
    let _ = style.set_property("white-space", "pre-wrap");
    let _ = style.set_property("overflow-wrap", "break-word");

    mirror.set_text_content(Some(&value[..byte]));
    let marker = document
        .create_element("span")
        .ok()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()?;
    marker.set_text_content(Some("\u{200b}"));
    mirror.append_child(&marker).ok()?;
    document.body()?.append_child(&mirror).ok()?;

    let mirror_rect = mirror.get_bounding_client_rect();
    let marker_rect = marker.get_bounding_client_rect();
    let textarea_rect = textarea.get_bounding_client_rect();
    let line_height = computed
        .get_property_value("line-height")
        .ok()
        .and_then(|value| value.trim_end_matches("px").parse::<f64>().ok())
        .filter(|height| *height > 0.0)
        .unwrap_or_else(|| marker_rect.height())
        .max(1.0);

    let anchor = CaretAnchor {
        x: marker_rect.left() - mirror_rect.left() + textarea_rect.left()
            - textarea.scroll_left() as f64,
        y: marker_rect.top() - mirror_rect.top() + textarea_rect.top()
            - textarea.scroll_top() as f64,
        line_height,
    };
    mirror.remove();
    Some(anchor)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn utf16_to_byte(text: &str, caret: u32) -> Option<usize> {
    let mut offset = 0;
    for (index, ch) in text.char_indices() {
        if offset == caret {
            return Some(index);
        }
        offset += ch.len_utf16() as u32;
    }
    (offset == caret).then_some(text.len())
}

/// Estimated size of the floating emoji suggestion list. This mirrors the
/// `.composer-emoji-suggestions` rule from `assets/app.css`; it is used only to
/// clamp/flip the list inside the viewport, and a wrong estimate still yields a
/// visible list (see `SuggestionList`). The root font size is read live because
/// the appearance setting and browser text zoom change `rem`.
///
/// `.composer-emoji-suggestions` lays out five `2.75rem` columns with
/// `0.125rem` gaps, `0.25rem` padding and a 1px border; its cells are at least
/// `max(44px, 2.5rem)` tall. At most five suggestions are fetched, so the list is
/// one row and its width is capped by `max-inline-size: calc(100vw - 1rem)`.
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn floating_list_size() -> Option<(f64, f64)> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let root = document.document_element()?;
    let rem = window
        .get_computed_style(&root)
        .ok()??
        .get_property_value("font-size")
        .ok()?
        .trim_end_matches("px")
        .parse::<f64>()
        .ok()?;
    if !(rem.is_finite() && rem > 0.0) {
        return None;
    }
    let viewport_width = window.visual_viewport().map(|viewport| viewport.width()).or_else(|| {
        window
            .inner_width()
            .ok()
            .and_then(|value| value.as_f64())
    })?;
    let width = (5.0 * 2.75 * rem + 4.0 * 0.125 * rem + 2.0 * 0.25 * rem + 2.0)
        .min(viewport_width - 1.0 * rem)
        .max(0.0);
    let height = (2.5f64 * rem).max(44.0) + 2.0 * 0.25 * rem + 2.0;
    Some((width, height))
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn place_suggestion(anchor: CaretAnchor, width: f64, height: f64) -> Option<(f64, f64)> {
    let window = web_sys::window()?;
    let (left, top, right, bottom) = if let Some(viewport) = window.visual_viewport() {
        (
            viewport.offset_left(),
            viewport.offset_top(),
            viewport.offset_left() + viewport.width(),
            viewport.offset_top() + viewport.height(),
        )
    } else {
        let viewport_width = window
            .inner_width()
            .ok()
            .and_then(|value| value.as_f64())
            .unwrap_or(1024.0);
        let viewport_height = window
            .inner_height()
            .ok()
            .and_then(|value| value.as_f64())
            .unwrap_or(768.0);
        (0.0, 0.0, viewport_width, viewport_height)
    };

    let margin = 8.0;
    let min_left = left + margin;
    let max_left = (right - margin - width).max(min_left);
    let min_top = top + margin;
    let max_top = (bottom - margin - height).max(min_top);
    let mut x = anchor.x.clamp(min_left, max_left);
    let mut y = anchor.y + anchor.line_height + 4.0;
    if y + height > bottom - margin {
        y = anchor.y - height - 4.0;
    }
    y = y.clamp(min_top, max_top);
    if x + width > right - margin {
        x = max_left;
    }
    Some((x, y))
}
