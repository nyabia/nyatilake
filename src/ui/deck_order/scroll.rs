use dioxus::prelude::*;

pub(super) fn jump(id: String, focus: bool) {
    let eval = document::eval(r#"
        const [id, focus] = await dioxus.recv();
        await new Promise(requestAnimationFrame);
        if (!id) {
            if (focus && document.activeElement === document.body) document.getElementById('deck-start')?.focus();
            return;
        }
        const cell = document.getElementById('deck-cell-' + id);
        if (!cell?.getClientRects().length) return;
        if (focus && document.activeElement !== document.body && !cell.contains(document.activeElement)) return;
        const stack = cell.parentElement;
        const track = stack.parentElement;
        const card = cell.getBoundingClientRect();
        const frame = track.getBoundingClientRect();
        const bounds = stack.getBoundingClientRect();
        const start = getComputedStyle(track).direction === 'rtl' ? 'right' : 'left';
        track.scrollLeft += bounds[start] - frame[start];
        if (card.top < bounds.top || card.bottom > bounds.bottom) stack.scrollTop += card.top - bounds.top;
        if (focus && document.activeElement === document.body) {
            document.getElementById('deck-gear-' + id)?.focus({preventScroll: true});
        }
        const tab = document.getElementById('deck-tab-' + id);
        if (!tab?.getClientRects().length) return;
        const tabBounds = tab.getBoundingClientRect();
        const bar = tab.parentElement;
        const barBounds = bar.getBoundingClientRect();
        if (tabBounds.left < barBounds.left) bar.scrollLeft += tabBounds.left - barBounds.left;
        else if (tabBounds.right > barBounds.right) bar.scrollLeft += tabBounds.right - barBounds.right;
    "#);
    let _ = eval.send((id, focus));
}

pub(super) fn use_scroll_watch(on_select: Callback<String>) -> Callback<MountedEvent> {
    let mut watcher = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *watcher.peek() {
            let _ = eval.send(());
        }
    });
    use_callback(move |_| {
        let eval = document::eval(r#"
            const track = document.getElementById('deck-track');
            if (!track) return;
            const overlap = (first, last, start, end) => Math.max(0, Math.min(last, end) - Math.max(first, start));
            const settled = event => {
                if (!track.hasAttribute('data-track-selection') || !track.getClientRects().length) return;
                const horizontal = event.target === track;
                const scroller = event.target;
                if (!horizontal && !scroller.classList?.contains('deck-stack')) return;
                const frame = track.getBoundingClientRect();
                const visibleWidth = element => {
                    const {left, right} = element.getBoundingClientRect();
                    return overlap(left, right, frame.left, frame.right);
                };
                const active = document.getElementById('deck-cell-' + track.dataset.shortcutKey);
                let stack = scroller;
                if (horizontal) {
                    if (active && visibleWidth(active) >= Math.min(active.offsetWidth, track.clientWidth) / 2) return;
                    let width = 0;
                    for (const candidate of track.children) {
                        const visible = visibleWidth(candidate);
                        if (visible > width) { width = visible; stack = candidate; }
                    }
                    if (width === 0) return;
                } else if (active?.parentElement !== stack || visibleWidth(stack) === 0) return;
                const bounds = stack.getBoundingClientRect();
                const visibleHeight = element => {
                    const {top, bottom} = element.getBoundingClientRect();
                    return overlap(top, bottom, bounds.top, bounds.top + stack.clientHeight);
                };
                if (active?.parentElement === stack && visibleHeight(active) >= Math.min(active.offsetHeight, stack.clientHeight) / 2) return;
                let chosen;
                let height = 0;
                for (const candidate of stack.children) {
                    const visible = visibleHeight(candidate);
                    if (visible > height) { height = visible; chosen = candidate; }
                }
                if (chosen && chosen !== active) dioxus.send(chosen.dataset.shortcutKey);
            };
            track.addEventListener('scrollend', settled, true);
            try { await dioxus.recv(); }
            finally { track.removeEventListener('scrollend', settled, true); }
        "#);
        watcher.set(Some(eval));
        spawn(async move {
            let mut eval = eval;
            while let Ok(id) = eval.recv::<String>().await {
                on_select.call(id);
            }
        });
    })
}
