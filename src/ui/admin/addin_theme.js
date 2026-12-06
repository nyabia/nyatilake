const [id, scope] = await dioxus.recv();
const frame = document.getElementById(id);
if (!frame?.getAttribute('src')?.startsWith(scope)) return;

const root = document.documentElement;
const tokens = [
    '--bg', '--surface', '--surface-alt', '--surface-sunken',
    '--field-bg', '--field-placeholder', '--ink', '--text', '--muted', '--border',
    '--hover-bg', '--hover-border', '--focus-ring', '--selection-bg',
    '--danger', '--danger-bg', '--danger-border', '--accent', '--accent-contrast',
    '--teal', '--teal-dark', '--teal-soft', '--overlay', '--shadow-popover', '--shadow-dialog',
    '--tooltip-bg', '--tooltip-ink', '--radius-control', '--radius-surface', '--motion-duration',
];

function syncTheme() {
    if (!frame.isConnected) return;
    const child = frame.contentDocument;
    if (!child) return;
    const url = new URL(child.URL);
    if (url.origin !== location.origin || !url.pathname.startsWith(scope) || !url.pathname.endsWith('.html')) return;

    const target = child.documentElement;
    const computed = getComputedStyle(root);
    target.dataset.theme = root.dataset.theme === 'dark' ? 'dark' : 'light';
    target.style.colorScheme = computed.colorScheme;
    for (const token of tokens) {
        const value = computed.getPropertyValue(token === '--text' ? '--ink' : token).trim();
        if (value) target.style.setProperty(token, value);
        else target.style.removeProperty(token);
    }
}

const observer = new MutationObserver(syncTheme);
try {
    frame.addEventListener('load', syncTheme);
    observer.observe(root, {attributeFilter: ['data-theme', 'style']});
    syncTheme();
    await dioxus.recv();
} finally {
    observer.disconnect();
    frame.removeEventListener('load', syncTheme);
}
