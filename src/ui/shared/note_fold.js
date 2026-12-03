const viewport = document.getElementById(await dioxus.recv());
if (!viewport) return;
const limit = viewport.previousElementSibling;
const body = viewport.firstElementChild;
let clipped = new Set();
let tall = false;

function updateControls() {
    const folded = viewport.hasAttribute('data-folded');
    if (!folded && !clipped.size) return;

    const next = new Set();
    if (folded) {
        const bottom = viewport.getBoundingClientRect().bottom;
        const toggle = viewport.nextElementSibling;
        for (const control of body.querySelectorAll('a[href], button, [tabindex]')) {
            const ours = clipped.has(control);
            if (control.getBoundingClientRect().bottom <= bottom || (!ours && control.hasAttribute('inert'))) continue;
            if (!ours) {
                if (control.contains(document.activeElement)) toggle?.focus({preventScroll: true});
                const popoverId = control.getAttribute('popovertarget');
                const popover = popoverId && document.getElementById(popoverId);
                if (popover?.matches(':popover-open')) popover.hidePopover();
                control.setAttribute('inert', '');
            }
            next.add(control);
        }
    }
    for (const control of clipped) {
        if (!next.has(control)) control.removeAttribute('inert');
    }
    clipped = next;
}

function measure() {
    if (!viewport.getClientRects().length) return;
    const needsFold = body.getBoundingClientRect().height > limit.getBoundingClientRect().height;
    if (needsFold !== tall) {
        tall = needsFold;
        dioxus.send(tall);
    }
    updateControls();
}

// Unclipped layout and the CSS limit can change independently. Mutations and
// image loads also catch moved links when the overall body height is unchanged.
const resize = new ResizeObserver(measure);
resize.observe(body);
resize.observe(limit);
const updates = new MutationObserver(measure);
updates.observe(viewport, {attributes: true, attributeFilter: ['data-folded']});
updates.observe(body, {subtree: true, childList: true, characterData: true, attributes: true,
    attributeFilter: ['class', 'style', 'href', 'tabindex']});
body.addEventListener('load', measure, true);
document.fonts.addEventListener('loadingdone', measure);
try {
    await dioxus.recv();
} finally {
    resize.disconnect();
    updates.disconnect();
    body.removeEventListener('load', measure, true);
    document.fonts.removeEventListener('loadingdone', measure);
    for (const control of clipped) control.removeAttribute('inert');
}
