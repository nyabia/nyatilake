const panel = document.getElementById(await dioxus.recv());
if (!panel) return;
const trigger = panel.previousElementSibling;
const group = panel.parentElement;
const viewport = window.visualViewport;
const root = document.documentElement;
const info = '.column-info-popover:popover-open';
const otherOverlay = 'dialog[open], :popover-open:not(.column-info-popover)';
const isOpen = () => panel.matches(':popover-open');
const close = () => { if (isOpen()) panel.hidePopover(); };
let hovered = false, pinned = false, stopWatching;

function place() {
    const rect = trigger.getBoundingClientRect();
    const x = viewport?.offsetLeft ?? 0, y = viewport?.offsetTop ?? 0;
    const width = viewport?.width ?? root.clientWidth, height = viewport?.height ?? root.clientHeight;
    const right = x + width, bottom = y + height;
    if (trigger.closest('[hidden], [inert]') || rect.right <= x || rect.left >= right
        || rect.bottom <= y || rect.top >= bottom) {
        close();
        return;
    }

    const margin = 8;
    panel.style.setProperty('--column-info-width', `${Math.max(0, width - 2 * margin)}px`);
    const panelWidth = panel.offsetWidth;
    const panelHeight = panel.scrollHeight + 2 * panel.clientTop;
    const above = rect.top - y - margin, below = bottom - rect.bottom - margin;
    const useAbove = panelHeight > below && above > below;
    // Keep the panel flush with the button so a pointer can move onto the text.
    panel.toggleAttribute('data-above', useAbove);
    panel.style.setProperty('--column-info-height', `${Math.max(0, useAbove ? above : below)}px`);
    panel.style.left = `${Math.max(x + margin, Math.min(right - margin - panelWidth, rect.right - panelWidth))}px`;
    panel.style.top = `${useAbove ? rect.top : rect.bottom}px`;
}

function watch() {
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    const capture = { ...options, capture: true };
    const outside = event => { if (!group.contains(event.target)) close(); };
    document.addEventListener('pointerdown', outside, capture);
    document.addEventListener('click', outside, capture);
    document.addEventListener('keydown', event => {
        if (event.key !== 'Escape' || event.defaultPrevented) return;
        event.preventDefault();
        if (panel.contains(document.activeElement)) trigger.focus({ preventScroll: true });
        close();
    }, capture);
    document.addEventListener('beforetoggle', event => {
        if ((event.newState === 'open' && event.target !== panel)
            || (event.newState === 'closed' && event.target.contains(trigger))) close();
    }, capture);

    let frame = 0;
    const schedule = () => {
        if (!frame) frame = requestAnimationFrame(() => { frame = 0; place(); });
    };
    window.addEventListener('scroll', event => {
        if (event.target === document || (event.target instanceof Element && event.target.contains(trigger))) schedule();
    }, { ...capture, passive: true });
    window.addEventListener('resize', schedule, options);
    viewport?.addEventListener('scroll', schedule, options);
    viewport?.addEventListener('resize', schedule, options);

    const resize = new ResizeObserver(schedule);
    resize.observe(group.parentElement);
    const cell = trigger.closest('.deck-cell');
    if (cell) resize.observe(cell);
    resize.observe(panel);
    const visibility = new IntersectionObserver(([entry]) => { if (!entry.isIntersecting) close(); });
    visibility.observe(trigger);
    const state = new MutationObserver(schedule);
    for (let ancestor = group.parentElement; ancestor; ancestor = ancestor.parentElement) {
        state.observe(ancestor, { attributeFilter: ['hidden', 'inert'] });
    }

    stopWatching = () => {
        listeners.abort();
        resize.disconnect();
        visibility.disconnect();
        state.disconnect();
        cancelAnimationFrame(frame);
    };
    place();
}

function show() {
    if (isOpen() || trigger.closest('[hidden], [inert], [popover]:not(:popover-open)')) return;
    // An enclosing picker is the surface this trigger belongs to, not a competing overlay.
    for (const overlay of document.querySelectorAll(otherOverlay)) {
        if (!overlay.contains(trigger)) return;
    }
    document.querySelector(info)?.hidePopover();
    panel.showPopover();
    trigger.setAttribute('aria-expanded', 'true');
    watch();
}

const listeners = new AbortController();
const options = { signal: listeners.signal };
group.addEventListener('pointerenter', event => {
    if (event.pointerType === 'touch') return;
    hovered = true;
    show();
}, options);
group.addEventListener('pointerleave', event => {
    if (event.pointerType === 'touch') return;
    hovered = false;
    if (!pinned && !group.matches(':focus-within')) close();
}, options);
trigger.addEventListener('focus', show, options);
group.addEventListener('focusout', event => {
    if (!pinned && !hovered && !group.contains(event.relatedTarget)) close();
}, options);
trigger.addEventListener('click', () => {
    if (pinned) {
        close();
    } else {
        // Hover or focus may already have shown it. First activation pins it.
        show();
        pinned = isOpen();
    }
}, options);
panel.addEventListener('beforetoggle', event => {
    if (event.newState !== 'closed') return;
    pinned = false;
    trigger.setAttribute('aria-expanded', 'false');
    stopWatching?.();
    stopWatching = undefined;
}, options);

try { await dioxus.recv(); }
finally {
    close();
    listeners.abort();
    stopWatching?.();
}
