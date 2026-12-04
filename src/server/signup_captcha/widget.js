(() => {
    'use strict';
    const mount = document.getElementById('captcha');
    const { parent, channel, sitekey } = mount.dataset;
    const send = (kind, payload = '') => window.parent.postMessage(`${channel}\n${kind}\n${payload}`, parent);

    window.nyatiCaptchaReady = () => {
        try {
            const provider = window.hcaptcha || window.grecaptcha;
            provider.render(mount, {
                sitekey,
                size: 'compact',
                callback: token => send('solved', token),
                'expired-callback': () => send('expired'),
                'error-callback': () => send('error'),
            });
            send('ready');
        } catch {
            send('error');
        }
    };
    // Capture resource errors before the async SDK is parsed.
    window.addEventListener('error', event => {
        if (event.target?.id === 'provider-sdk') send('error');
    }, true);
})();
