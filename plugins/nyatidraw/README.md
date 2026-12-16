# NyatiDraw attachment extension

This webapp-only package adds a drawing action to NyatiLake's composer. The
package contains no executable code: `manifest.json` is the only file the
installation command needs. The independent package is licensed under
[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE).

NyatiLake does **not** install this package automatically. Startup seeding is
limited to isCat, whose existing installs depend on its Person property. A new
attachment-action manifest is not readable by an older server build, so seeding
it at startup would break a rolling replacement; install it explicitly once
every replica runs the same build. Installation never replaces an installed
version or re-enables a disabled one. Manage it under **Admin → Extensions** or
with:

```sh
nyatilake extensions list
nyatilake extensions disable io.github.nyabia.nyatidraw <digest>
nyatilake extensions enable io.github.nyabia.nyatidraw <digest>
```

To install another compatible editor without rebuilding NyatiLake, put its
`manifest.json` in its own directory, give it a distinct reverse-DNS `id`, and
run `nyatilake extensions install <directory>`. To replace an installed version,
bump its SemVer `version` and run `nyatilake extensions update <directory>`.
Adding or changing an editor URL on an installed package requires
`--approve-editor-destination`.

### Rollout order across replicas

An older server build cannot decode a newer manifest's `webapp.actions`, and
`active_manifests`-based paths then fail with 503 until the package is disabled
or that build is gone (this affects remote account storage, for example). Because
startup no longer seeds this package, installing it is always an explicit step:

1. Verify the running image digest on **every web and worker replica**. A
   successful health probe is not a build identifier. Keep the package
   uninstalled while rollback to a pre-action build is required.
2. `./server extensions install plugins/nyatidraw` from the release image (the
   directory and `manifest.json` ship in it), or `update` with
   `--approve-editor-destination` for a URL change.
3. Confirm the action appears in **Admin → Extensions** and that one drawing
   round-trip still attaches to the draft.

Rollback is not symmetric, because the two failure modes differ:

- **Before installing:** an older replica ignores the absent row entirely; just
  roll back the images.
- **After installing:** prefer a rollback build that understands the manifest.
  If an emergency rollback to an older build is necessary, disable the package
  **using the newer build first**. This restores operations that read only
  enabled packages, including remote account storage. The older admin catalog
  and `extensions list` still decode disabled rows and may fail. Do not leave
  the package enabled or manually delete registry rows to work around this.

## Composer action

The v1 package manifest allows one `webapp.actions` entry at
`composer.attachment/v1`. It requires approval for the `composer` capability.
`label` is the button's accessible name; `icon` is a supported Lucide name
(`pencil`, `brush`, `palette`, or `image-plus`). `url` must be HTTPS, without
credentials, on a different registrable site from the app, including private
public suffix rules. A sibling subdomain on the same site is not sufficient.

`attachment-editor/v1` uses the embedding messages of
[NyatiDraw](https://github.com/nyabia/nyatidraw) to return one image file to the current
draft. NyatiLake opens the declared URL in an isolated frame only after the user
selects the action. The editor can see what the user draws there, but receives
no NyatiLake login credentials, account ID, draft text, or existing attachments.

NyatiLake requests a new 1920×1080 canvas. If `ready.supportsCanvasBackground`
is `true`, it requests `config.canvas.background: "white"`: a white bottom
layer and a separate selected transparent drawing layer. Restored projects
keep their own dimensions and layers. Other hosts' defaults are unaffected.

When the composer accepts WebP and the editor advertises `ready.supportsWebP: true`,
the broker sends `init.config.exportFormat: "webp"`. Otherwise it omits that key
for the original PNG contract; installed package manifests need no changes. A WebP
request requires a lossless WebP with valid VP8L frame data, not a PNG with a
different MIME. The broker checks chunk headers and byte limits before decoding, checks dimensions and
creates `drawing-<session>.webp` (`image/webp`) or `.png` (`image/png`).
With `ready.supportsAnimatedWebP: true` as well, the broker also requests
`init.config.animation: true`. Single-frame work still returns a still WebP.
Multi-frame work returns an animated WebP (`VP8X`, `ANIM`, one full-canvas
`ANMF`/`VP8L` per exposure). Timing, repeats, playback loop and transparency
are preserved; onion-skin previews are never included. Exceeding 64 million
total frame pixels or either side's byte budget is an error, not a request to
flatten. A still-WebP-only or PNG-only editor receives no animation option.
The media server independently decodes and sanitizes uploads. An animated
WebP remains animated in the viewer/download; its preview is a still image.

If `ready.supportsRecovery` is `true` and browser storage and locking are
available, `init.recoveryKey` identifies one unfinished drawing per NyatiLake
origin, signed-in account, and action in this browser profile. Each launch
still uses a fresh protocol session. The host stores only a random key; the
editor keeps the layered project in its own IndexedDB. Once the editor shows
**자동 복구 저장됨**, closing and reopening the action resumes that checkpoint.
A second tab cannot edit it simultaneously. Browser data removal, storage
failure, or checkpoint expiry can prevent recovery; export NTDR for a permanent copy.

**완료** uploads the validated drawing and adds it to the invoking draft without
publishing the post. Only then does the host retire its key and send
`ack {requestId, attached:true}`. Closing without attaching or a failed upload
preserves the last checkpoint. Without recovery, the image stays local until
post submission; save the project before closing. Escape or a click outside
the drawing does not discard it.

An editor advertising `ready.supportsRecentProjects: true` can also receive
`init.recentKey` alongside `recoveryKey`. This independent 32-digit random hex
key stays local to this browser, account, action and editor origin across
completed drawings. Neither key goes in a URL. Only a successful final
checkpoint and `ack { attached: true }` allow the editor to add the layered
project to its recent list. NyatiLake never receives the project bytes.

A compatible NyatiDraw offers **새 그림** and **최근 프로젝트** on the next
launch without an unfinished draft. Selecting a recent item opens an editable
copy. The editor sends `choosing-project` and `project-chosen` during startup
so the host does not time out a person choosing a project. Up to two completed
projects remain for up to 30 days, subject to browser quota, storage partitioning
and eviction. This requires both the new broker and a supporting editor;
older installations retain the unfinished-draft behavior only.

Reconnecting to NyatiLake refreshes the approved actions without reloading the
drawing. **완료** becomes available again when the same action is confirmed for
the same account and draft. If the check fails, use **다시 확인**. A disabled or
changed action cannot attach an image. You can still save the open drawing
locally from **더 보기** while attachment is unavailable.

### Optional v1 editor capabilities

The origin- and session-scoped handshake remains `ready` → host `init` →
`initialized`. Both editor messages may carry a string array `capabilities`.
The host reads preset support only from `ready` and command support only
from `initialized`. Commands use the regular v1 envelope (`channel:
"nyatidraw"`, `version: 1`, `session`, `type`).

If `ready.supportsHostToolbar` is `true`, NyatiLake sends
`init.config.hostToolbar: true` and provides the upper integration bar. The
editor may then omit its duplicate integration controls. Without that explicit
flag, it must keep its own controls, including with older NyatiLake versions.
The host never crops an older editor's controls. The bar's **더 보기** menu
contains the editor destination, full status and available export commands.

| Capability | Host behavior |
| --- | --- |
| `host-complete` | If in `initialized`, show **완료** immediately left of **닫기** and send `request-complete`. The editor returns its normal `complete` with an editor-generated `requestId` and the negotiated image; only the usual validated attachment and `ack` flow closes the workbench. |
| `project-download` | If in `initialized`, show **작업 파일** in **더 보기** and send `request-project-download`; the editor performs its normal project download in place. |
| `png-download` | If in `initialized`, show **PNG 다운로드** in **더 보기** and send `request-png-download`. |
| `png-copy` | If in `initialized`, show **PNG 복사** in **더 보기** and send `request-png-copy`. Clipboard access is subject to browser permission and user-activation rules; the editor must report failures instead of claiming success. |
| `layer-preset` | If in `ready`, include `config.preset: { background: "white", drawingLayer: "transparent" }` in `init`. The editor must create an actual white bottom layer with the transparent drawing layer active. |

[NyatiDraw alpha.24](https://github.com/nyabia/nyatidraw/blob/65b8324/apps/web/src/browser.js#L35-L129)
advertises neither recovery nor background support and opens with a single
transparent layer. Use the editor's own **완료** or **작업 파일** controls when
it does not advertise host commands. NyatiLake does not overlay a fake background.

For NyatiDraw maintainers, [the editor-side patch](upstream-host-actions.patch)
applies to `65b83249cb`. It connects the optional messages to the existing PNG
and project exporters and creates two editable layers for the preset. Apply it
in the **editor** checkout with `git am /path/to/upstream-host-actions.patch`.
It is not loaded by NyatiLake or required to install the manifest. The public
editor must ship the change before its host-bar commands become available.
