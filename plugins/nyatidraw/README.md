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
[NyatiDraw](https://github.com/nyabia/nyatidraw) to return one PNG to the current
draft. NyatiLake opens the declared URL in an isolated frame only after the user
selects the action. The editor can see what the user draws there, but does not
receive the app's session, draft, or existing attachments. The returned PNG
uses the same attachment and publication path as a picked or pasted file.

The workbench covers the viewport. Use **닫기** and confirm to discard; tapping
outside the drawing area or pressing Escape does not discard it. **완료**
attaches a validated PNG to the invoking draft and closes only after the
attachment is added. A rejected export leaves the workbench open.

### Optional v1 editor capabilities

The origin- and session-scoped handshake remains `ready` → host `init` →
`initialized`. Both editor messages may carry a string array `capabilities`.
The host reads preset support only from `ready` and command support only
from `initialized`. Commands use the regular v1 envelope (`channel:
"nyatidraw"`, `version: 1`, `session`, `type`).

| Capability | Host behavior |
| --- | --- |
| `host-complete` | If in `initialized`, show **완료** immediately left of **닫기** and send `request-complete`. The editor returns its normal `complete` with an editor-generated `requestId` and PNG; only the usual validated attachment and `ack` flow closes the workbench. |
| `project-download` | If in `initialized`, show **작업 파일** and send `request-project-download`; the editor performs its normal project download in place. |
| `layer-preset` | If in `ready`, include `config.preset: { background: "white", drawingLayer: "transparent" }` in `init`. The editor must create an actual white bottom layer with the transparent drawing layer active. |

[NyatiDraw's current v1 shim](https://github.com/nyabia/nyatidraw/blob/65b8324/apps/web/src/browser.js#L35-L129)
does not advertise these capabilities or accept the host commands or preset.
In that version, use the editor's own **완료** or **작업 파일** controls. It opens
with a single transparent layer; use the editor's own white-background layer
action if desired. NyatiLake does not alter the editor UI or fake a background.

For NyatiDraw maintainers, [the editor-side patch](upstream-host-actions.patch)
applies to `65b83249cb`. It connects the optional messages to the existing PNG
and project exporters and creates two editable layers for the preset. Apply it
in the **editor** checkout with `git am /path/to/upstream-host-actions.patch`.
It is not loaded by NyatiLake or required to install the manifest. The public
editor must ship the change before its host-bar commands become available.
