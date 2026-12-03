const strip = document.getElementById(await dioxus.recv());
strip?.addEventListener('wheel', event => {
    // Horizontal/diagonal gestures, Shift-wheel and zoom use the browser's native behavior.
    if (!event.cancelable || event.defaultPrevented || event.deltaX || !event.deltaY ||
        event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return;
    const unit = event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? strip.clientWidth :
        event.deltaMode === WheelEvent.DOM_DELTA_LINE ? parseFloat(getComputedStyle(strip).fontSize) : 1;
    const before = strip.scrollLeft;
    strip.scrollLeft = before + event.deltaY * unit;
    if (strip.scrollLeft !== before) event.preventDefault();
}, {passive: false});
