const popup = document.getElementById(await dioxus.recv());
if (!popup?.showPopover) return;
const wrapper = popup.parentElement;
const trigger = popup.previousElementSibling;
const link = trigger.closest('a');
const focusTarget = link ?? trigger;
const open = () => popup.matches(':popover-open');
let transient = false;
let frame = 0;
let observer;

function position() {
    frame = 0;
    if (!open()) return;
    const rect = trigger.getBoundingClientRect();
    const box = popup.getBoundingClientRect();
    const viewport = window.visualViewport;
    const left = viewport?.offsetLeft ?? 0;
    const top = viewport?.offsetTop ?? 0;
    const right = left + (viewport?.width ?? window.innerWidth);
    const bottom = top + (viewport?.height ?? window.innerHeight);
    const x = Math.max(left + 4, Math.min(rect.left + (rect.width - box.width) / 2, right - box.width - 4));
    const above = rect.top - box.height >= top + 4;
    const y = above ? rect.top - box.height : Math.min(rect.bottom, bottom - box.height - 4);
    popup.style.left = `${x}px`;
    popup.style.top = `${Math.max(top + 4, y)}px`;
}
function schedule() {
    if (!frame) frame = requestAnimationFrame(position);
}
function watch(event) {
    observer?.disconnect();
    if (event.newState === 'open') {
        observer = new MutationObserver(() => {
            if (!popup.isConnected) {
                window.removeEventListener('scroll', schedule, true);
                window.removeEventListener('resize', schedule);
                window.visualViewport?.removeEventListener('resize', schedule);
                window.visualViewport?.removeEventListener('scroll', schedule);
                observer.disconnect();
            }
        });
        observer.observe(document, {childList: true, subtree: true});
    }
    const method = event.newState === 'open' ? 'addEventListener' : 'removeEventListener';
    window[method]('scroll', schedule, true);
    window[method]('resize', schedule);
    window.visualViewport?.[method]('resize', schedule);
    window.visualViewport?.[method]('scroll', schedule);
    if (event.newState === 'open') schedule();
}
popup.addEventListener('toggle', watch);
const show = () => {
    if (!open()) {
        transient = true;
        popup.showPopover({source: trigger});
        position();
    }
};
const hide = () => { if (transient && open()) popup.hidePopover(); };
wrapper.addEventListener('pointerenter', event => { if (event.pointerType === 'mouse') show(); });
wrapper.addEventListener('pointerleave', () => {
    if (!wrapper.matches(':focus-within')) hide();
});
focusTarget.addEventListener('focus', () => {
    if (!focusTarget.matches(':focus-visible')) return;
    if (!link || link.querySelector('.body-emoji-linked') === trigger) show();
});
wrapper.addEventListener('focusout', event => {
    if (!wrapper.contains(event.relatedTarget) && !wrapper.matches(':hover')) hide();
});
if (!link) {
    trigger.addEventListener('click', event => {
        if (transient && open()) event.preventDefault();
        transient = false;
    });
}
