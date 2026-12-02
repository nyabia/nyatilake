const catalog = document.getElementById(await dioxus.recv());
const popup = catalog?.querySelector('.emoji-picker-info');
if (!popup?.showPopover) return;
const picker = catalog.closest('[popover]');
let trigger = null;
let frame = 0;
let observer;
let watching = false;
const choice = target => target instanceof Element ? target.closest('.emoji-catalog-grid button[aria-label]:not(:disabled)') : null;
const open = () => popup.matches(':popover-open');
function position() {
    frame = 0;
    if (!trigger?.isConnected || !open()) return hide();
    const rect = trigger.getBoundingClientRect();
    const scroller = trigger.closest('.emoji-catalog-content').getBoundingClientRect();
    if (rect.bottom <= scroller.top || rect.top >= scroller.bottom) return hide();
    const box = popup.getBoundingClientRect();
    const viewport = window.visualViewport;
    const left = viewport?.offsetLeft ?? 0;
    const top = viewport?.offsetTop ?? 0;
    const right = left + (viewport?.width ?? window.innerWidth);
    const bottom = top + (viewport?.height ?? window.innerHeight);
    const x = Math.max(left + 4, Math.min(rect.left + (rect.width - box.width) / 2, right - box.width - 4));
    const y = rect.top - box.height >= top + 4 ? rect.top - box.height : Math.min(rect.bottom, bottom - box.height - 4);
    popup.style.left = `${x}px`;
    popup.style.top = `${Math.max(top + 4, y)}px`;
}
function schedule() { if (!frame) frame = requestAnimationFrame(position); }
function closeWithPicker(event) { if (event.newState === 'closed') hide(); }
function watch(method) {
    picker?.[method]('beforetoggle', closeWithPicker);
    window[method]('scroll', schedule, true);
    window[method]('resize', schedule);
    window.visualViewport?.[method]('resize', schedule);
    window.visualViewport?.[method]('scroll', schedule);
}
function hide() {
    if (open()) popup.hidePopover();
    if (watching) watch('removeEventListener');
    watching = false;
    observer?.disconnect();
    trigger = null;
}
function show(button) {
    if (!button || !catalog.contains(button)) return;
    trigger = button;
    popup.textContent = button.getAttribute('aria-label');
    if (!open()) {
        popup.showPopover({source: button});
        watch('addEventListener');
        watching = true;
        observer = new MutationObserver(() => { if (!catalog.isConnected || !trigger?.isConnected) hide(); });
        observer.observe(document, {childList: true, subtree: true});
    }
    position();
}
catalog.addEventListener('pointerover', event => {
    if (event.pointerType === 'mouse') show(choice(event.target));
});
catalog.addEventListener('pointerout', event => {
    const button = choice(event.target);
    if (button && button !== choice(event.relatedTarget) && !button.matches(':focus-visible')) hide();
});
catalog.addEventListener('focusin', event => {
    const button = choice(event.target);
    if (button?.matches(':focus-visible')) show(button);
});
catalog.addEventListener('focusout', event => {
    if (choice(event.target) && !choice(event.target).matches(':hover')) hide();
});
catalog.addEventListener('click', event => { if (choice(event.target)) hide(); });
