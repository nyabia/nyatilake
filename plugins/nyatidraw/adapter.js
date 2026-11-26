// SPDX-License-Identifier: MIT OR Apache-2.0
//
// NyatiDraw attachment adapter for NyatiLake.
// Upstream SDK: NyatiDraw web-integration/nyatidraw.js
// Pinned version: v0.1.0-alpha.24
// Upstream license: MIT OR Apache-2.0
// Upstream repository: https://github.com/nyabia/nyatidraw
//
// The upstream SDK is vendored verbatim next to this file as `nyatidraw.js`
// (same tag, byte for byte; sha256 recorded in manifest.json and README.md).
// The host serves both files from this folder as its own same-origin module
// assets and hands the SDK module namespace to `openNyati`, so the
// authenticated composer never executes third-party JavaScript from a CDN.
//
// The SDK opens the deployed NyatiDraw editor in a popup and returns a PNG.
// Only the finished PNG crosses back to NyatiLake; drawing state stays in the
// editor and no user content is sent anywhere by this adapter.

function blobToBase64(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result);
      resolve(result.slice(result.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error || new Error("PNG를 읽지 못했어요."));
    reader.readAsDataURL(blob);
  });
}

export function openNyati(sdk, options) {
  return sdk.openNyatiPopup({
    editorUrl: options.editorUrl,
    config: options.config,
    async onComplete(result) {
      const base64 = await blobToBase64(result.blob);
      await options.onComplete({ ...result, base64 });
    },
    onCancel: options.onCancel,
    onError: options.onError,
    onClose: options.onClose,
  });
}
