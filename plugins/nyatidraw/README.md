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
