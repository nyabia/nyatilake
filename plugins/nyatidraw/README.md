# NyatiDraw attachment plugin

This folder contains a small, independently licensed attachment extension for
NyatiLake's composer. It is not part of the AGPL-covered host; it interacts with
the host only through the documented attachment extension manifest and the
composer's existing media upload pipeline.

- Manifest: `manifest.json`
- Adapter: `adapter.js`
- License: `MIT OR Apache-2.0` (see `LICENSE-MIT` and `LICENSE-APACHE`)

## Manifest

The host reads a manifest with these fields:

| Field | Meaning |
| --- | --- |
| `schema` | Manifest schema version. |
| `id` | Stable plugin id used for button state and draft ownership. |
| `name`, `description` | Button label and tooltip. |
| `icon` | Lucide icon name selected by the host (currently `pencil`, `brush`, `palette`, `image-plus`). |
| `adapter` | ES module filename next to the manifest. |
| `license`, `homepage` | Attribution shown in package documentation. |
| `editor` | Trusted HTTPS editor URL passed to the adapter. |
| `config` | Initial NyatiDraw editor config. |
| `sdk` | Pinned upstream SDK file, version, license, and sha256 for attribution. |

## Pinned upstream SDK

The upstream NyatiDraw web embedding SDK v1 is vendored verbatim in this folder
at the pinned tag `v0.1.0-alpha.24`:

```text
plugins/nyatidraw/nyatidraw.js
sha256 4c5befbda823feb002079c1a5e799a515351a3fe62aba8f9ac9e88ae25012575
```

It was fetched from
`https://raw.githubusercontent.com/nyabia/nyatidraw/v0.1.0-alpha.24/web-integration/nyatidraw.js`
and is byte-identical to the jsDelivr copy of the same tag. Upstream repository:
<https://github.com/nyabia/nyatidraw>. The SDK is dual-licensed
`MIT OR Apache-2.0`; the adapter keeps the same license and attribution (see
`LICENSE-MIT` and `LICENSE-APACHE`). The editor itself is the deployed
<https://nyabia.github.io/nyatidraw/draw/> build.

Both files are declared in the host as same-origin hashed ES-module assets: the
SDK is served unminified exactly as reviewed, the adapter imports nothing from
the network, and the host passes the SDK module namespace to
`openNyati(sdk, options)`. Opening the composer therefore never fetches
third-party JavaScript from a CDN; the only remote origin involved is the
editor popup itself. To roll the SDK forward, replace `nyatidraw.js` with the
new pinned tag, update `manifest.json`'s `sdk.version`/`sdk.sha256` and this
README, and the host picks up the new hashed asset path automatically.

## Behavior

- Opens the NyatiDraw editor in a popup from the composer button immediately to
  the right of the media attach button.
- The user draws and presses **Done**; the editor returns a validated PNG.
- The adapter converts the PNG to base64 and hands it to the host.
- The host applies the same attachment limits, size checks, preview, error, and
  upload path as picked or pasted files. The PNG is added to the draft, not
  uploaded separately.
- Cancel, close, startup failure, acceptance failure, and stale-draft results
  are surfaced through the composer's error/progress UI. Closing or switching
  the draft disposes the editor session.
- No drawing state or user content is sent to NyatiLake until the PNG is
  accepted; the editor runs at the deployed HTTPS origin.
- The editor needs WebGPU; without a WebGPU adapter it reports a startup error
  and leaves the composer draft untouched.
