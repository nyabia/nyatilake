// Implements NyatiDraw's embedding wire v1, based on its MIT-licensed
// web-integration/nyatidraw.js (v0.1.0-alpha.24), copyright 2026 NyatiDraw contributors.
// See plugins/nyatidraw/LICENSE-MIT and https://github.com/nyabia/nyatidraw.
(() => {
  "use strict";
  const parentOrigin = location.origin;
  const { editorUrl, editorProtocol, actionId, accountId, appOrigin, session, maxBytes } = document.body.dataset;
  const editor = new URL(editorUrl);
  const frame = document.getElementById("nyatilake-editor-frame");
  const editorWindow = frame.contentWindow;
  frame.setAttribute("allow", "clipboard-write");
  const cap = Number(maxBytes);
  const hostChannel = "nyatilake-attachment-editor";
  const editorChannel = "nyatidraw";
  const requestPattern = /^[A-Za-z0-9_-]{1,128}$/;
  let state = "waiting";
  let request = null;
  let capabilities = [];
  let hostToolbar = false;
  let hostConfirmsUpload = false;
  let hostAcceptsWebP = false;
  let exportFormat = "png";
  let animation = false;
  let recoverySlot;
  let recoveryKey;
  let recentKey;
  let releaseSlot;
  let closeEvent;
  let timer;

  if (parent === window || !editorWindow) return;
  if (editor.protocol !== "https:" || appOrigin !== parentOrigin || !isSecureContext) {
    parent.postMessage({ channel: hostChannel, version: 1, session, type: "unavailable" }, parentOrigin);
    return;
  }
  const sendHost = (type, data = {}) =>
    parent.postMessage({ channel: hostChannel, version: 1, session, type, ...data }, parentOrigin);
  const sendEditor = (type, data = {}) =>
    editorWindow.postMessage({ channel: editorChannel, version: 1, session, type, ...data }, editor.origin);
  const close = (type) => {
    clearTimeout(timer);
    state = "closed";
    window.removeEventListener("message", receive);
    frame.remove();
    releaseSlot?.();
    sendHost(type);
  };
  const reject = (requestId, message) => sendEditor("error", { requestId, message });
  const parseCapabilities = (value) =>
    Array.isArray(value) && value.every((item) => typeof item === "string") ? value : [];
  const rejectImage = (requestId, message) => {
    reject(requestId, message);
    sendHost("result-error", { message });
  };
  function validWebP(view, width, height) {
    const size = view.byteLength;
    const le = p => view.getUint32(p, true);
    const u24 = p => le(p) & 0xffffff;
    const tag = p => view.getUint32(p);
    function lossless(p, end) {
      if (end - p < 14 || tag(p) !== 0x5650384c) return false; // VP8L
      const n = le(p + 4), bits = le(p + 9);
      return n >= 5 && p + 8 + n + n % 2 === end && view.getUint8(p + 8) === 0x2f &&
        bits >>> 29 === 0 && (bits & 0x3fff) + 1 === width && ((bits >>> 14) & 0x3fff) + 1 === height;
    }
    if (tag(0) !== 0x52494646 || le(4) !== size - 8 || tag(8) !== 0x57454250) return false;
    if (tag(12) === 0x5650384c) return lossless(12, size);
    if (!animation || size < 44 || tag(12) !== 0x56503858 || le(16) !== 10 ||
        le(20) !== 0x12 || u24(24) + 1 !== width || u24(27) + 1 !== height ||
        tag(30) !== 0x414e494d || le(34) !== 6) return false; // VP8X + ANIM
    let frames = 0;
    for (let p = 44; p < size;) {
      if (size - p < 38 || tag(p) !== 0x414e4d46) return false; // ANMF
      const end = p + 8 + le(p + 4);
      if (end > size || u24(p + 8) !== 0 || u24(p + 11) !== 0 ||
          u24(p + 14) + 1 !== width || u24(p + 17) + 1 !== height ||
          !u24(p + 20) || view.getUint8(p + 23) !== 2 || !lossless(p + 24, end)) return false;
      if (++frames > 256 || frames * width * height > 64000000) return false;
      p = end;
    }
    return frames >= 2;
  }
  async function drawingFile({ bytes, mime, width, height }) {
    if (mime !== `image/${exportFormat}` || !(bytes instanceof ArrayBuffer) ||
        bytes.byteLength < (exportFormat === "png" ? 33 : 25) || bytes.byteLength > cap ||
        !Number.isInteger(width) || width < 1 || width > 4096 ||
        !Number.isInteger(height) || height < 1 || height > 4096 || width * height > 16777216) return null;
    const header = new DataView(bytes);
    if (exportFormat === "webp") {
      if (!validWebP(header, width, height)) return null;
    } else if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a ||
               header.getUint32(8) !== 13 || header.getUint32(12) !== 0x49484452 ||
               header.getUint32(16) !== width || header.getUint32(20) !== height) return null;

    try {
      const file = new File([bytes], `drawing-${session}.${exportFormat}`, { type: mime });
      const bitmap = await createImageBitmap(file);
      const matches = bitmap.width === width && bitmap.height === height;
      bitmap.close();
      return matches ? file : null;
    } catch {
      return null;
    }
  }
  function initialize(config) {
    state = "initializing";
    const message = { config };
    if (recoveryKey) message.recoveryKey = recoveryKey;
    if (recentKey) message.recentKey = recentKey;
    sendEditor("init", message);
  }
  function persistentKey(slot) {
    let key = localStorage.getItem(slot);
    if (key === null) {
      key = crypto.randomUUID().replaceAll("-", "");
      localStorage.setItem(slot, key);
    }
    return key.length === 32 && /^[0-9a-f]{32}$/.test(key) ? key : undefined;
  }
  async function initializeRecovery(config, supportsRecent) {
    state = "acquiring";
    recoverySlot = `nyatilake:attachment-recovery:${JSON.stringify([accountId, actionId, editor.origin])}`;
    try {
      await navigator.locks.request(recoverySlot, { ifAvailable: true }, async lock => {
        if (state !== "acquiring") return;
        if (!lock) {
          close("recovery-busy");
          return;
        }
        recoveryKey = persistentKey(recoverySlot);
        if (recoveryKey && supportsRecent) {
          try {
            recentKey = persistentKey(`${recoverySlot}:recent`);
          } catch { /* The existing draft can still be recovered. */ }
        }
        initialize(config);
        if (recoveryKey) await new Promise(resolve => { releaseSlot = resolve; });
      });
    } catch {
      // Without durable storage or mutual exclusion, do not issue a transient key.
      if (state === "acquiring") initialize(config);
    }
  }
  async function submit(data) {
    const { requestId } = data;
    const deadline = Date.now() + (recoveryKey ? 120000 : 12000);
    state = "validating";
    timer = setTimeout(() => {
      state = "active";
      rejectImage(requestId, "그림 확인 시간이 초과되었어요. 다시 시도해 주세요.");
    }, 12000);
    const file = await drawingFile(data);
    if (state !== "validating" || requestId !== request) return;
    clearTimeout(timer);
    if (file && Date.now() < deadline) {
      state = "submitted";
      sendHost("complete", { requestId, file, deadline });
    } else {
      state = "active";
      rejectImage(requestId, `요청한 ${exportFormat.toUpperCase()} 그림을 읽지 못했거나 크기가 허용 범위를 벗어났어요.`);
    }
  }
  function acknowledge(event) {
    clearTimeout(timer);
    state = "closing";
    closeEvent = event;
    const attached = event === "closed" && !!recoveryKey;
    if (attached) {
      try {
        if (localStorage.getItem(recoverySlot) === recoveryKey) localStorage.removeItem(recoverySlot);
      } catch { /* The editor can still clear the finished project on ACK. */ }
    }
    sendEditor("ack", attached ? { requestId: request, attached: true } : { requestId: request });
    timer = setTimeout(() => close(event), attached ? 5000 : 1500);
  }
  function receive({ source, origin, data }) {
    if (!data || typeof data !== "object" || data.version !== 1 || data.session !== session) return;
    const { channel, requestId, type } = data;
    if (source === parent && origin === parentOrigin && channel === hostChannel) {
      if ((type === "start" || type === "start-with-upload-confirmation") && state === "waiting") {
        hostConfirmsUpload = type === "start-with-upload-confirmation";
        state = "starting";
        editor.searchParams.set("nyatiMode", "embed");
        hostToolbar = data.hostToolbar === true;
        hostAcceptsWebP = data.acceptsWebP === true;
        editor.searchParams.set("hostOrigin", parentOrigin);
        editor.searchParams.set("session", session);
        timer = setTimeout(() => close("unavailable"), 60000);
        frame.src = editor.href;
      } else if (state === "active" &&
          ((type === "request-complete" && capabilities.includes("host-complete")) ||
           (type === "request-project-download" && capabilities.includes("project-download")) ||
           (type === "request-png-download" && capabilities.includes("png-download")) ||
           (type === "request-png-copy" && capabilities.includes("png-copy")))) {
        sendEditor(type);
      } else if (state === "submitted" && requestId === request) {
        if (type === "accepted") acknowledge("closed");
        if (type === "rejected" && typeof data.message === "string") {
          state = "active";
          reject(request, data.message.slice(0, 500));
        }
      }
      return;
    }
    if (source !== editorWindow || origin !== editor.origin || channel !== editorChannel) return;
    if (state === "starting" && type === "ready") {
      const config = { canvas: { width: 1920, height: 1080 } };
      if (hostAcceptsWebP && data.supportsWebP === true) {
        exportFormat = "webp";
        config.exportFormat = exportFormat;
        if (data.supportsAnimatedWebP === true) config.animation = animation = true;
      }
      if (data.supportsHostToolbar === true && hostToolbar) config.hostToolbar = true;
      if (data.supportsCanvasBackground === true) config.canvas.background = "white";
      if (parseCapabilities(data.capabilities).includes("layer-preset")) {
        config.preset = { background: "white", drawingLayer: "transparent" };
      }
      if (data.supportsRecovery === true && hostConfirmsUpload && accountId && actionId) {
        void initializeRecovery(config, data.supportsRecentProjects === true);
      } else {
        initialize(config);
      }
    } else if (state === "initializing" && recentKey && type === "choosing-project") {
      clearTimeout(timer);
      state = "choosing";
    } else if (state === "choosing" && type === "project-chosen") {
      state = "initializing";
      timer = setTimeout(() => close("unavailable"), 60000);
    } else if (state === "initializing" && type === "initialized") {
      clearTimeout(timer);
      state = "active";
      capabilities = parseCapabilities(data.capabilities);
      sendHost("opened", {
        hostComplete: capabilities.includes("host-complete"),
        projectDownload: capabilities.includes("project-download"),
        pngDownload: capabilities.includes("png-download"),
        pngCopy: capabilities.includes("png-copy"),
        recovery: !!recoveryKey,
      });
    } else if (["starting", "initializing", "choosing"].includes(state) && type === "error") {
      close("unavailable");
    } else if (state === "active" && type === "error" && typeof data.message === "string") {
      sendHost("result-error", { message: data.message.slice(0, 500) });
    } else if (state === "closing" && type === "closed" && requestId === request) {
      close(closeEvent);
    } else if (state === "active" && (type === "complete" || type === "cancel") &&
               typeof requestId === "string" && requestPattern.test(requestId) && requestId !== request) {
      request = requestId;
      if (type === "cancel") {
        acknowledge("canceled");
      } else {
        void submit(data);
      }
    }
  }
  window.addEventListener("message", receive);
  sendHost("broker-ready", { url: editorUrl, protocol: editorProtocol, accountId });
})();
