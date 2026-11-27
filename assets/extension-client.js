const workers = new Map();
let epoch = 0;

export function reset(next) {
    if (next <= epoch) return;
    epoch = next;
    for (const worker of workers.values()) worker?.dispose(true);
    workers.clear();
}

class Extension {
    constructor(script, url) {
        this.worker = new Worker(script);
        this.queue = Promise.resolve();
        this.next = 1;
        this.queued = 0;
        this.ready = new Promise((resolve, reject) => {
            this.activate = resolve;
            this.deactivate = reject;
        });
        this.deadline = setTimeout(() => this.dispose(), 5000);
        this.worker.onmessage = ({ data }) => {
            if (this.closed) return;
            if (data.type === 'ready' && !this.started) {
                this.started = true;
                clearTimeout(this.deadline);
                this.activate();
            } else if (data.type === 'displayed' && this.pending?.id === data.id) {
                clearTimeout(this.deadline);
                const { resolve } = this.pending;
                this.pending = null;
                resolve(data.texts);
            } else {
                this.dispose();
            }
        };
        this.worker.onerror = () => this.dispose();
        this.worker.onmessageerror = () => this.dispose();
        this.worker.postMessage({ type: 'init', url });
    }

    run(texts) {
        if (this.closed || this.queued >= 64) return Promise.resolve(null);
        ++this.queued;
        const request = this.queue.then(async () => {
            await this.ready;
            if (this.closed) return null;
            return new Promise((resolve) => {
                const id = this.next++;
                this.pending = { id, resolve };
                this.deadline = setTimeout(() => this.dispose(), 750);
                this.worker.postMessage({ type: 'display', id, texts });
            });
        }).catch(() => {
            this.dispose();
            return null;
        }).finally(() => --this.queued);
        this.queue = request;
        return request;
    }

    dispose(graceful = false) {
        if (this.closed) return;
        this.closed = true;
        clearTimeout(this.deadline);
        this.deactivate();
        if (graceful && this.started && !this.pending) {
            try {
                this.worker.postMessage({ type: 'stop' });
                setTimeout(() => this.worker.terminate(), 50);
            } catch {
                this.worker.terminate();
            }
        } else {
            this.worker.terminate();
        }
        this.pending?.resolve(null);
        this.pending = null;
    }
}

export async function display(scope, digest, url, script, texts) {
    if (scope < epoch) return null;
    reset(scope);
    if (!workers.has(digest)) {
        if (workers.size >= 8) return null;
        try {
            workers.set(digest, new Extension(script, url));
        } catch {
            workers.set(digest, null);
        }
    }
    const result = await workers.get(digest)?.run(texts);
    return scope === epoch ? result : null;
}
