// Implements NyatiDraw's embedding wire v1, based on its MIT-licensed
// web-integration/nyatidraw.js (v0.1.0-alpha.24), copyright 2026 NyatiDraw contributors.
// See plugins/nyatidraw/LICENSE-MIT and https://github.com/nyabia/nyatidraw.
(() => {
  "use strict";
  const parentOrigin = location.origin;
  const { editorUrl, editorProtocol, appOrigin, session, maxBytes } = document.body.dataset;
  const editor = new URL(editorUrl);
  const frame = document.getElementById("nyatilake-editor-frame");
  const editorWindow = frame.contentWindow;
  const cap = Number(maxBytes);
  const hostChannel = "nyatilake-attachment-editor";
  const editorChannel = "nyatidraw";
  const requestPattern = /^[A-Za-z0-9_-]{1,128}$/;
  let state = "waiting";
  let request = null;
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
    sendHost(type);
  };
  const reject = (requestId, message) => sendEditor("error", { requestId, message });
  async function pngFile({ bytes, mime, width, height }) {
    if (mime !== "image/png" || !(bytes instanceof ArrayBuffer) || bytes.byteLength < 33 || bytes.byteLength > cap ||
        !Number.isInteger(width) || width < 1 || width > 4096 ||
        !Number.isInteger(height) || height < 1 || height > 4096 || width * height > 16777216) return null;
    const header = new DataView(bytes);
    if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a ||
        header.getUint32(8) !== 13 || header.getUint32(12) !== 0x49484452 ||
        header.getUint32(16) !== width || header.getUint32(20) !== height) return null;

    try {
      const file = new File([bytes], `drawing-${session}.png`, { type: mime });
      const bitmap = await createImageBitmap(file);
      const matches = bitmap.width === width && bitmap.height === height;
      bitmap.close();
      return matches ? file : null;
    } catch {
      return null;
    }
  }
  async function submit(data) {
    const { requestId } = data;
    const deadline = Date.now() + 12000;
    state = "validating";
    timer = setTimeout(() => {
      state = "active";
      reject(requestId, "그림 확인 시간이 초과되었어요. 다시 시도해 주세요.");
    }, 12000);
    const file = await pngFile(data);
    if (state !== "validating" || requestId !== request) return;
    if (file && Date.now() < deadline) {
      sendHost("complete", { requestId, file, deadline });
    } else {
      clearTimeout(timer);
      state = "active";
      reject(requestId, "PNG를 읽지 못했거나 파일 크기 또는 이미지 크기가 허용 범위를 벗어났어요.");
    }
  }
  function acknowledge() {
    clearTimeout(timer);
    state = "closing";
    sendEditor("ack", { requestId: request });
    timer = setTimeout(() => close("closed"), 1500);
  }
  function receive({ source, origin, data }) {
    if (!data || typeof data !== "object" || data.version !== 1 || data.session !== session) return;
    const { channel, requestId, type } = data;
    if (source === parent && origin === parentOrigin && channel === hostChannel) {
      if (type === "start" && state === "waiting") {
        state = "starting";
        editor.searchParams.set("nyatiMode", "embed");
        editor.searchParams.set("hostOrigin", parentOrigin);
        editor.searchParams.set("session", session);
        timer = setTimeout(() => close("unavailable"), 60000);
        frame.src = editor.href;
      } else if (state === "validating" && requestId === request) {
        if (type === "accepted") acknowledge();
        if (type === "rejected" && typeof data.message === "string") {
          clearTimeout(timer);
          state = "active";
          reject(request, data.message.slice(0, 500));
        }
      }
      return;
    }
    if (source !== editorWindow || origin !== editor.origin || channel !== editorChannel) return;
    if (state === "starting" && type === "ready") {
      state = "initializing";
      sendEditor("init", { config: { canvas: { width: 1024, height: 768 } } });
    } else if (state === "initializing" && type === "initialized") {
      clearTimeout(timer);
      state = "active";
      sendHost("opened");
    } else if ((state === "starting" || state === "initializing") && type === "error") {
      close("unavailable");
    } else if (state === "closing" && type === "closed" && requestId === request) {
      close("closed");
    } else if (state === "active" && (type === "complete" || type === "cancel") &&
               typeof requestId === "string" && requestPattern.test(requestId) && requestId !== request) {
      request = requestId;
      if (type === "cancel") {
        acknowledge();
      } else {
        void submit(data);
      }
    }
  }
  window.addEventListener("message", receive);
  sendHost("broker-ready", { url: editorUrl, protocol: editorProtocol });
})();
