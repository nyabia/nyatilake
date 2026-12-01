// Only the open reaction panel installs viewport listeners.
(() => {
    let popup, anchor, origin, committed, changing, resize, intersection, hoverTimer, closeTimer, frame;
    const viewport = window.visualViewport;
    const source = (target, selector) => {
        const button = target instanceof Element && target.closest(selector);
        return button && !button.disabled ? button : null;
    };
    const chip = target => source(target, 'button[data-reaction-emoji]');

    function position() {
        if (!popup.isConnected || !anchor.isConnected) {
            if (popup.matches(':popover-open')) close();
            else stopWatching();
            return;
        }
        const rect = anchor.getBoundingClientRect();
        const x = viewport?.offsetLeft ?? 0;
        const y = viewport?.offsetTop ?? 0;
        const width = viewport?.width ?? document.documentElement.clientWidth;
        const height = viewport?.height ?? document.documentElement.clientHeight;
        if (rect.bottom <= y || rect.top >= y + height || rect.right <= x || rect.left >= x + width) {
            close();
            return;
        }
        const margin = 8, gap = 4;
        const above = Math.max(0, rect.top - y - margin - gap);
        const below = Math.max(0, y + height - rect.bottom - margin - gap);
        // Keep the same side as the participant list arrives and grows.
        const placeBelow = below >= above;
        popup.style.setProperty('--reaction-popup-width', `${Math.max(0, width - 2 * margin)}px`);
        popup.style.setProperty('--reaction-popup-height', `${Math.max(above, below)}px`);
        const { width: measuredWidth, height: measuredHeight } = popup.getBoundingClientRect();
        const center = (rect.left + rect.right - measuredWidth) / 2;
        const left = Math.max(x + margin, Math.min(center, x + width - margin - measuredWidth));
        const top = placeBelow ? rect.bottom + gap : rect.top - gap - measuredHeight;
        popup.style.setProperty('--reaction-popup-left', `${left}px`);
        popup.style.setProperty('--reaction-popup-top', `${top}px`);
    }

    function schedulePosition() {
        if (!frame) frame = requestAnimationFrame(() => {
            frame = 0;
            if (popup) position();
        });
    }

    function watchPosition() {
        window.addEventListener('scroll', schedulePosition, true);
        window.addEventListener('resize', schedulePosition);
        viewport?.addEventListener('scroll', schedulePosition);
        viewport?.addEventListener('resize', schedulePosition);
        resize = new ResizeObserver(schedulePosition);
        resize.observe(anchor);
        resize.observe(popup);
        intersection = new IntersectionObserver(([entry]) => {
            if (popup && entry.target === anchor && !entry.isIntersecting) close();
        });
        intersection.observe(anchor);
        position();
    }

    function stopWatching() {
        window.removeEventListener('scroll', schedulePosition, true);
        window.removeEventListener('resize', schedulePosition);
        viewport?.removeEventListener('scroll', schedulePosition);
        viewport?.removeEventListener('resize', schedulePosition);
        resize?.disconnect();
        intersection?.disconnect();
        cancelAnimationFrame(frame);
        clearTimeout(closeTimer);
        popup = origin = anchor = resize = intersection = null;
        frame = 0;
    }

    function show(button, activate) {
        if (!button.isConnected || button.disabled) return;
        if (changing || (!activate && (popup ? committed : document.querySelector(':popover-open')))) return;
        if (origin !== button) {
            const panel = document.getElementById(button.dataset.reactionPopup);
            if (!panel) return;
            changing = true;
            popup?.hidePopover();
            const menu = button.closest('.note-more-popover');
            // Close the menu first, so the shared panel is not a nested popover.
            if (menu?.matches(':popover-open')) menu.hidePopover();
            popup = panel;
            origin = button;
            anchor = menu ? menu.previousElementSibling : button;
            committed = activate;
            if (button.hasAttribute('data-reaction-emoji')) panel.dataset.inspectEmoji = button.dataset.reactionEmoji;
            else delete panel.dataset.inspectEmoji;
            panel.showPopover({ source: anchor });
            watchPosition();
            changing = false;
        }
        if (activate && popup) {
            committed = true;
            focusPanel();
        }
    }

    function focusPanel() {
        popup.querySelector('[data-reaction-close]').focus({ preventScroll: true });
    }

    function close(restoreFocus = false) {
        const returnTo = anchor;
        changing = true;
        popup.hidePopover();
        if (restoreFocus) returnTo.focus({ preventScroll: true });
        changing = false;
    }

    function leave() {
        clearTimeout(closeTimer);
        if (committed || !popup) return;
        // Leave time to cross the gap between the chip and its top-layer panel.
        closeTimer = setTimeout(() => {
            if (popup && !anchor.matches(':hover,:focus-visible') && !popup.matches(':hover,:focus-within')) close();
        }, 180);
    }

    document.addEventListener('beforetoggle', event => {
        if (event.target === popup && event.newState === 'closed') stopWatching();
    }, true);
    document.addEventListener('pointerover', event => {
        if (event.pointerType !== 'mouse') return;
        const button = chip(event.target);
        if (popup && (popup.contains(event.target) || button === origin)) clearTimeout(closeTimer);
        if (button && !button.contains(event.relatedTarget)) {
            clearTimeout(hoverTimer);
            hoverTimer = setTimeout(() => show(button, false), 120);
        }
    });
    document.addEventListener('pointerout', event => {
        if (event.pointerType !== 'mouse') return;
        const button = chip(event.target);
        if (button && !button.contains(event.relatedTarget)) clearTimeout(hoverTimer);
        if (popup && (popup.contains(event.target) || origin.contains(event.target))) leave();
    });
    document.addEventListener('focusin', event => {
        clearTimeout(hoverTimer);
        if (popup?.contains(event.target)) clearTimeout(closeTimer);
        const button = chip(event.target);
        if (button?.matches(':focus-visible')) show(button, false);
    });
    document.addEventListener('focusout', event => {
        if (popup && (popup.contains(event.target) || origin.contains(event.target))) leave();
    });
    document.addEventListener('click', event => {
        if (event.target.closest?.('[data-reaction-close]') && popup?.contains(event.target)) {
            close(true);
            return;
        }
        const button = source(event.target, 'button[data-reaction-popup]');
        clearTimeout(hoverTimer);
        if (!button) return;
        event.preventDefault();
        if (popup && origin === button && committed) close(true);
        else show(button, true);
    });
    document.addEventListener('keydown', event => {
        if (!popup || event.defaultPrevented) return;
        if (event.key === 'Escape' && (event.target === anchor || popup.contains(event.target))) {
            event.preventDefault();
            event.stopPropagation();
            close(true);
        } else if (event.key === 'Tab' && !event.shiftKey && event.target === anchor && !committed) {
            event.preventDefault();
            focusPanel();
        }
    });
})();
