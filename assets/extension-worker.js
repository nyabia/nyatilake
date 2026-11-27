const limit = 65536;
const maxFragments = 2048;
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
let guest;
let handler;
let starting = false;
let registrationError = false;

function register(event, callback) {
    if (!starting || event !== 2 || handler !== undefined) {
        registrationError = true;
        return 1;
    }
    handler = callback;
    return 0;
}

function checkLimits(bytes) {
    if (bytes.length < 8 || new DataView(bytes.buffer).getUint32(0) !== 0x0061736d) {
        throw new Error('expected binary WebAssembly');
    }
    let at = 8;
    let memory = false;
    const read = (end) => {
        let value = 0;
        for (let shift = 0; shift <= 28 && at < end; shift += 7) {
            const b = bytes[at++];
            if (shift === 28 && b > 15) break;
            value += (b & 127) * 2 ** shift;
            if (b < 128) return value;
        }
        throw new Error('invalid WebAssembly section');
    };
    const limits = (end, allowed) => {
        if (read(end) !== 1) throw new Error('unbounded extension resource');
        const min = read(end);
        const max = read(end);
        if (min > max || max > allowed || at !== end) throw new Error('extension resource too large');
    };
    // The browser only exposes current sizes, not the declared growth bounds.
    while (at < bytes.length) {
        const section = bytes[at++];
        const size = read(bytes.length);
        const end = at + size;
        if (end > bytes.length) throw new Error('invalid WebAssembly section size');
        if (section === 4) {
            const count = read(end);
            if (count === 1 && bytes[at++] === 0x70) {
                limits(end, 1024);
            } else if (count !== 0 || at !== end) {
                throw new Error('unsupported extension table');
            }
        } else if (section === 5) {
            if (read(end) !== 1) throw new Error('expected one extension memory');
            limits(end, 64);
            memory = true;
        }
        at = end;
    }
    if (!memory) throw new Error('missing extension memory');
}

async function start(path) {
    const url = new URL(path, self.location.origin);
    if (url.origin !== self.location.origin) throw new Error('invalid extension URL');
    const response = await fetch(url, { cache: 'no-store', redirect: 'error' });
    if (!response.ok) throw new Error('inactive extension');
    const bytes = new Uint8Array(await response.arrayBuffer());
    checkLimits(bytes);
    const module = await WebAssembly.compile(bytes);
    if (WebAssembly.Module.imports(module).some(item =>
        item.module !== 'nyatilake' || item.name !== 'register' || item.kind !== 'function'
    )) throw new Error('unsupported extension import');

    guest = (await WebAssembly.instantiate(module, { nyatilake: { register } })).exports;
    if (registrationError || !(guest.memory instanceof WebAssembly.Memory)
        || typeof guest.input_buffer !== 'function' || typeof guest.dispatch !== 'function') {
        throw new Error('invalid extension exports');
    }
    starting = true;
    const status = guest.on_start(2);
    starting = false;
    if (status !== 0 || registrationError || handler === undefined) {
        throw new Error('invalid extension registration');
    }
}

function display(fragments) {
    if (!guest || !Array.isArray(fragments) || fragments.length === 0 || fragments.length > maxFragments) {
        throw new Error('invalid display batch');
    }
    const encoded = fragments.map(fragment => encoder.encode(fragment));
    const size = encoded.reduce((total, fragment) => total + 4 + fragment.length, 0);
    if (size > limit) throw new Error('display batch too large');

    const input = guest.input_buffer() >>> 0;
    const buffer = new Uint8Array(guest.memory.buffer, input, size);
    const view = new DataView(buffer.buffer, input, size);
    let at = 0;
    for (const fragment of encoded) {
        view.setUint32(at, fragment.length, true);
        buffer.set(fragment, at + 4);
        at += 4 + fragment.length;
    }

    const output = BigInt.asUintN(64, guest.dispatch(handler, size));
    const len = Number(output & 0xffffffffn);
    const start = Number(output >> 32n);
    if (registrationError || len === 0 || len > 4 * size) throw new Error('invalid display result');
    const result = new Uint8Array(guest.memory.buffer, start, len);
    const lengths = new DataView(result.buffer, start, len);
    at = 0;
    const texts = encoded.map(fragment => {
        const size = lengths.getUint32(at, true);
        at += 4;
        if (size > 4 * fragment.length || size > len - at || (size === 0 && fragment.length !== 0)) {
            throw new Error('invalid display fragment');
        }
        const text = decoder.decode(result.subarray(at, at + size));
        at += size;
        return text;
    });
    if (at !== len) throw new Error('extra display data');
    return texts;
}

self.onmessage = async ({ data }) => {
    try {
        switch (data.type) {
            case 'init':
                await start(data.url);
                self.postMessage({ type: 'ready' });
                break;
            case 'display':
                self.postMessage({ type: 'displayed', id: data.id, texts: display(data.texts) });
                break;
            case 'stop':
                guest?.on_stop?.();
                self.close();
                break;
        }
    } catch {
        self.postMessage({ type: 'failed' });
        self.close();
    }
};
