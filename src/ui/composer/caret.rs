use dioxus::prelude::*;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn textarea(editor: &MountedData) -> Option<&web_sys::HtmlTextAreaElement> {
    use web_sys::wasm_bindgen::JsCast;
    editor.downcast::<web_sys::Element>()?.dyn_ref()
}

pub(super) fn use_caret_placement(id: String) -> Callback<MountedEvent> {
    let mut placement = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *placement.peek() {
            let _ = eval.send(());
        }
    });
    use_callback(move |_| {
        let eval = document::eval(PLACE_AT_CARET);
        let _ = eval.send(&id);
        placement.set(Some(eval));
    })
}

// The mirror retains the text after the caret: wrapping a truncated line can
// leave the caret on the previous line when its word really starts on the next.
const PLACE_AT_CARET: &str = r#"
    const list = document.getElementById(await dioxus.recv());
    const field = list?.previousElementSibling;
    if (!(field instanceof HTMLTextAreaElement)) return;

    const mirror = document.createElement('div');
    mirror.setAttribute('aria-hidden', 'true');
    mirror.style.cssText = 'position:fixed;left:0;top:0;visibility:hidden;pointer-events:none;box-sizing:border-box;border:0;overflow:hidden';
    const prefix = document.createTextNode('');
    const suffix = document.createTextNode('');
    mirror.append(prefix, suffix);
    document.body.append(mirror);
    const range = document.createRange();

    function locate() {
        const css = getComputedStyle(field);
        for (const property of [
            'font-family', 'font-size', 'font-weight', 'font-style', 'font-stretch', 'font-variant',
            'font-kerning', 'font-feature-settings', 'font-variation-settings', 'line-height',
            'letter-spacing', 'word-spacing', 'text-align', 'text-indent', 'text-transform',
            'direction', 'unicode-bidi', 'tab-size', 'white-space', 'overflow-wrap', 'word-break',
            'padding-top', 'padding-right', 'padding-bottom', 'padding-left',
        ]) {
            mirror.style.setProperty(property, css.getPropertyValue(property));
        }

        const rect = field.getBoundingClientRect();
        const left = rect.left + field.clientLeft;
        const top = rect.top + field.clientTop;
        mirror.style.width = `${rect.width - (field.offsetWidth - field.clientWidth)}px`;
        prefix.data = field.value.slice(0, field.selectionStart);
        // Keep a final empty line measurable without adding width at an exact wrap.
        suffix.data = field.value.slice(field.selectionStart) || '\u200b';
        range.setStart(suffix, 0);
        range.collapse(true);

        const caret = range.getBoundingClientRect();
        const x = left + caret.left - field.scrollLeft;
        const y = top + caret.top - field.scrollTop;
        const leading = Math.max(0, ((parseFloat(css.lineHeight) || caret.height) - caret.height) / 2);
        return {x, y: y - leading, bottom: y + caret.height + leading,
            left, top, right: left + field.clientWidth, end: top + field.clientHeight};
    }

    function visibleInEditor(caret) {
        const center = (caret.y + caret.bottom) / 2;
        const {x} = caret;
        if (x < caret.left || x > caret.right || center < caret.top || center > caret.end) return false;
        for (let node = field.parentElement; node && node !== document.body; node = node.parentElement) {
            const css = getComputedStyle(node);
            if (css.overflowX === 'visible' && css.overflowY === 'visible') continue;
            const rect = node.getBoundingClientRect();
            const left = rect.left + node.clientLeft;
            const top = rect.top + node.clientTop;
            if (css.overflowX !== 'visible' && (x < left || x > left + node.clientWidth)) return false;
            if (css.overflowY !== 'visible' && (center < top || center > top + node.clientHeight)) return false;
        }
        return true;
    }

    const viewport = window.visualViewport;
    let frame = 0;
    function place() {
        frame = 0;
        if (!list.isConnected || field !== document.activeElement || field.selectionStart !== field.selectionEnd) {
            list.removeAttribute('data-caret-visible');
            return;
        }

        const caret = locate();
        const left = viewport?.offsetLeft ?? 0;
        const top = viewport?.offsetTop ?? 0;
        const width = viewport?.width ?? document.documentElement.clientWidth;
        const height = viewport?.height ?? document.documentElement.clientHeight;
        const right = left + width;
        const bottom = top + height;
        if (!visibleInEditor(caret) || caret.x < left || caret.x > right || caret.bottom < top || caret.y > bottom) {
            list.removeAttribute('data-caret-visible');
            return;
        }

        const margin = 4;
        const gap = 3;
        list.style.setProperty('--suggestion-viewport-width', `${Math.max(0, width - 2 * margin)}px`);
        const box = list.getBoundingClientRect();
        const clamp = (value, lower, upper) => Math.min(Math.max(lower, upper), Math.max(lower, value));
        const x = clamp(caret.x, left + margin, right - margin - box.width);
        const below = caret.bottom + gap;
        const above = caret.y - gap - box.height;
        const y = clamp(below + box.height <= bottom - margin || above < top + margin
            ? below : above, top + margin, bottom - margin - box.height);
        list.style.left = `${x}px`;
        list.style.top = `${y}px`;
        list.setAttribute('data-caret-visible', '');
    }

    const schedule = () => { if (!frame) frame = requestAnimationFrame(place); };
    const observer = new ResizeObserver(schedule);
    observer.observe(field);
    observer.observe(list);
    const events = new AbortController();
    const {signal} = events;
    for (const event of ['input', 'keyup', 'click', 'select', 'selectionchange']) {
        field.addEventListener(event, schedule, {signal});
    }
    window.addEventListener('scroll', schedule, {capture:true, passive:true, signal});
    window.addEventListener('resize', schedule, {signal});
    viewport?.addEventListener('resize', schedule, {signal});
    viewport?.addEventListener('scroll', schedule, {signal});
    schedule();

    try { await dioxus.recv(); }
    finally {
        events.abort();
        observer.disconnect();
        cancelAnimationFrame(frame);
        mirror.remove();
    }
"#;
