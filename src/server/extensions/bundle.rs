use crate::extensions::{Manifest, WidgetModule, WidgetValue, SERVER_STATUS_PACK};
use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, fs::File, io::Read, path::Path};

const MAX_MANIFEST: usize = 64 * 1024;
const MAX_MODULE: usize = 8 * 1024 * 1024;
const MAX_ADMIN_ASSET: usize = 8 * 1024 * 1024;
const MAX_ADMIN_ASSETS_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct Bundle {
    pub manifest: Manifest,
    pub digest: String,
    pub artifacts: Vec<Artifact>,
    pub widgets: Vec<InstalledWidget>,
    pub admin_assets: Vec<AdminAsset>,
    server: Option<usize>,
    web: Option<usize>,
}

pub(super) struct Artifact {
    pub digest: String,
    pub bytes: Cow<'static, [u8]>,
}

pub(super) struct AdminAsset {
    pub path: String,
    pub digest: String,
    pub bytes: Cow<'static, [u8]>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct InstalledWidget {
    pub id: String,
    pub label: String,
    pub module: WidgetModule,
}

impl Bundle {
    pub(super) fn from_dir(root: &Path) -> anyhow::Result<Self> {
        let root = root.canonicalize().context("open package directory")?;
        let manifest = read(&root, "manifest.json", MAX_MANIFEST)?;
        Self::load(&manifest, |path| {
            let limit = if path.ends_with(".json") {
                WidgetModule::MAX_BYTES
            } else {
                MAX_MODULE
            };
            read(&root, path, limit).map(Cow::Owned)
        })
    }

    pub(super) fn builtin() -> anyhow::Result<Self> {
        Self::load(
            include_bytes!("../../../plugins/iscat/manifest.json"),
            |path| {
                ensure!(
                    path == "iscat.wasm",
                    "unknown built-in isCat artifact: {path}"
                );
                Ok(Cow::Borrowed(include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/iscat.wasm"
                ))))
            },
        )
    }

    pub(super) fn builtin_deck_pack() -> anyhow::Result<Self> {
        Self::load(
            include_bytes!("../../../plugins/deck-clock/manifest.json"),
            builtin_deck_asset,
        )
    }

    pub(super) fn builtin_server_status() -> anyhow::Result<Self> {
        Self::load(
            include_bytes!("../../../plugins/server-status/manifest.json"),
            |path| {
                ensure!(
                    path == "fleet.json",
                    "unknown server status widget asset: {path}"
                );
                Ok(Cow::Borrowed(include_bytes!(
                    "../../../plugins/server-status/fleet.json"
                )))
            },
        )
    }

    pub(super) fn load(
        raw_manifest: &[u8],
        mut resolve: impl FnMut(&str) -> anyhow::Result<Cow<'static, [u8]>>,
    ) -> anyhow::Result<Self> {
        let manifest = Manifest::parse(raw_manifest)?;
        let server_path = manifest.server.as_ref().map(|s| s.module.as_str());
        let web_path = manifest.webapp.as_ref().and_then(|w| w.module.as_deref());
        let mut artifacts = Vec::new();
        let mut add = |path: &str, web| -> anyhow::Result<usize> {
            let bytes = resolve(path)?;
            ensure!(bytes.len() <= MAX_MODULE, "{path} exceeds 8 MiB");
            super::super::text_plugin::validate(&bytes, web).with_context(|| {
                format!(
                    "invalid {} module {path}",
                    if web { "web" } else { "server" }
                )
            })?;
            let index = artifacts.len();
            artifacts.push(Artifact {
                digest: checksum(&bytes),
                bytes,
            });
            Ok(index)
        };
        let server = server_path.map(|path| add(path, false)).transpose()?;
        let web = match web_path {
            Some(path) if Some(path) == server_path => server,
            path => path.map(|path| add(path, true)).transpose()?,
        };
        if let Some(index) = web.filter(|index| Some(*index) == server) {
            super::super::text_plugin::validate(&artifacts[index].bytes, true)
                .context("invalid shared module in web role")?;
        }

        let mut hash = Sha256::new();
        hash.update(b"nyatilake-extension-package/v1\0");
        hash.update((raw_manifest.len() as u64).to_be_bytes());
        hash.update(raw_manifest);
        for i in [server, web].into_iter().flatten() {
            hash.update(artifacts[i].digest.as_bytes());
        }
        let mut widgets = Vec::new();
        if let Some(web) = &manifest.webapp {
            if !web.widgets.is_empty() {
                hash.update(b"\0deck-widget/v1\0");
            }
            for widget in &web.widgets {
                let bytes = resolve(&widget.module)?;
                let module = WidgetModule::parse(&bytes)
                    .with_context(|| format!("invalid widget module {}", widget.module))?;
                let status = module
                    .rows
                    .iter()
                    .any(|row| matches!(row.value, WidgetValue::ServerStatus {}));
                if manifest.id == SERVER_STATUS_PACK {
                    ensure!(
                        status && module.rows.len() == 1,
                        "the server-status pack only accepts single-row server-status modules"
                    );
                } else {
                    ensure!(
                        !status,
                        "the server-status row is reserved for the bundled admin pack"
                    );
                }
                hash.update(Sha256::digest(&bytes));
                widgets.push(InstalledWidget {
                    id: widget.id.clone(),
                    label: widget.label.clone(),
                    module,
                });
            }
        }
        let mut admin_assets = Vec::new();
        if let Some(page) = &manifest.admin_page {
            let mut total = 0usize;
            let paths =
                std::iter::once(page.entry.as_str()).chain(page.assets.iter().map(String::as_str));
            for path in paths {
                let bytes = resolve(path)?;
                ensure!(bytes.len() <= MAX_ADMIN_ASSET, "{path} exceeds 8 MiB");
                total = total
                    .checked_add(bytes.len())
                    .context("admin page assets exceed 32 MiB")?;
                ensure!(
                    total <= MAX_ADMIN_ASSETS_BYTES,
                    "admin page assets exceed 32 MiB"
                );
                let digest = checksum(&bytes);
                hash.update((path.len() as u64).to_be_bytes());
                hash.update(path.as_bytes());
                hash.update(digest.as_bytes());
                admin_assets.push(AdminAsset {
                    path: path.to_owned(),
                    digest,
                    bytes,
                });
            }
        }
        let digest = data_encoding::HEXLOWER.encode(&hash.finalize());
        Ok(Self {
            manifest,
            digest,
            artifacts,
            widgets,
            admin_assets,
            server,
            web,
        })
    }

    pub(super) fn server_digest(&self) -> Option<&str> {
        self.server
            .map(|index| self.artifacts[index].digest.as_str())
    }

    pub(super) fn web_digest(&self) -> Option<&str> {
        self.web.map(|index| self.artifacts[index].digest.as_str())
    }
}

fn builtin_deck_asset(path: &str) -> anyhow::Result<Cow<'static, [u8]>> {
    let bytes: &[u8] = match path {
        "clock.json" => include_bytes!("../../../plugins/deck-clock/clock.json"),
        "calendar.json" => include_bytes!("../../../plugins/deck-clock/calendar.json"),
        "shortcuts.json" => include_bytes!("../../../plugins/deck-clock/shortcuts.json"),
        _ => anyhow::bail!("unknown built-in deck widget asset: {path}"),
    };
    Ok(Cow::Borrowed(bytes))
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

fn read(root: &Path, relative: &str, limit: usize) -> anyhow::Result<Vec<u8>> {
    let path = root.join(relative);
    let actual = path
        .canonicalize()
        .with_context(|| format!("resolve {relative}"))?;
    ensure!(
        actual == path && actual.starts_with(root),
        "package file may not be a symlink: {relative}"
    );
    let metadata = actual
        .metadata()
        .with_context(|| format!("inspect {relative}"))?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit as u64,
        "{relative} is not a regular file within the byte limit"
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(actual)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "{relative} exceeds the byte limit");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_packages_cannot_claim_the_server_status_surface() {
        let raw = include_bytes!("../../../plugins/server-status/manifest.json");
        let module = include_bytes!("../../../plugins/server-status/fleet.json");
        let load = |manifest: &serde_json::Value| {
            Bundle::load(manifest.to_string().as_bytes(), |_| {
                Ok(Cow::Borrowed(module))
            })
        };
        let mut manifest: serde_json::Value = serde_json::from_slice(raw).unwrap();
        assert!(Bundle::builtin_server_status().is_ok());

        manifest["capabilities"] = serde_json::json!(["admin-node-load", "deck-widget"]);
        assert!(
            load(&manifest).is_err(),
            "admin pack also exposed to member catalogs"
        );

        manifest["id"] = serde_json::json!("org.example.widgets");
        assert!(
            load(&manifest).is_err(),
            "public package claimed privileged telemetry surface"
        );
    }

    #[test]
    fn package_digest_pins_exact_manifest_bytes_even_without_wasm() {
        let raw = br#"{"manifest_version":1,"id":"test.example.schema","name":"Schema","version":"1.0.0","license":"MIT","webapp":{},"federation":{"properties":[{"on":"Person","type":"boolean","iri":"https://example.test/ns#flag"}]}}"#;
        let bundle = |bytes: &[u8]| {
            Bundle::load(bytes, |_| {
                panic!("schema-only package must not look up a module")
            })
            .unwrap()
        };
        let padded = [raw.as_slice(), b"\n"].concat();
        assert!(bundle(raw).artifacts.is_empty());
        assert_eq!(bundle(raw).digest, bundle(raw).digest);
        assert_ne!(bundle(raw).digest, bundle(&padded).digest);
    }

    #[test]
    fn nyatidraw_directory_is_a_standalone_declarative_package() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/plugins/nyatidraw"));
        let installed = Bundle::from_dir(root).unwrap();
        assert_eq!(installed.manifest.id, "io.github.nyabia.nyatidraw");
        assert!(installed.artifacts.is_empty());
        assert!(installed.server_digest().is_none());
        assert!(installed.web_digest().is_none());
        // The directory ships the real attachment contract, not just an id.
        let action = installed.manifest.attachment().unwrap();
        assert_eq!(
            action.editor().unwrap().as_str(),
            "https://nyabia.github.io/nyatidraw/draw/"
        );
    }

    #[test]
    fn built_in_package_validates_both_roles_on_one_artifact() {
        let bundle = Bundle::builtin().unwrap();
        assert_eq!(bundle.manifest.id, "io.github.nyabia.iscat");
        assert_eq!(bundle.artifacts.len(), 1);
        assert!(bundle.server_digest().is_some());
        assert_eq!(bundle.server_digest(), bundle.web_digest());
    }

    #[test]
    fn widget_asset_bytes_are_part_of_the_pinned_package_digest() {
        let manifest = include_bytes!("../../../plugins/deck-clock/manifest.json");
        let bundled = Bundle::builtin_deck_pack().unwrap();
        let changed = Bundle::load(manifest, |path| {
            let bytes = builtin_deck_asset(path)?;
            if path == "calendar.json" {
                Ok(Cow::Owned([bytes.as_ref(), b"\n"].concat()))
            } else {
                Ok(bytes)
            }
        })
        .unwrap();

        assert_ne!(bundled.digest, changed.digest);
        assert!(bundled.server_digest().is_none());
        assert!(bundled.web_digest().is_none());
        assert!(bundled.artifacts.is_empty());
        let shipped = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/plugins/deck-clock"));
        assert_eq!(Bundle::from_dir(shipped).unwrap().digest, bundled.digest);

        let directory = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/plugins/deck-clock/examples/static"
        ));
        let non_clock = Bundle::from_dir(directory).unwrap();
        assert_eq!(non_clock.widgets[0].module.period_ms(), None);
    }

    #[test]
    fn admin_page_entry_is_stored_and_asset_bytes_are_digest_pinned() {
        let manifest = br#"{
            "manifest_version":1,"id":"org.example.admin","name":"Admin","version":"1.0.0","license":"MIT",
            "capabilities":["admin-page"],
            "admin_page":{"entry":"admin/index.html","assets":["admin/main.js"]}
        }"#;
        let load = |main: &'static [u8]| {
            Bundle::load(manifest, |path| match path {
                "admin/index.html" => Ok(Cow::Borrowed(b"<html></html>")),
                "admin/main.js" => Ok(Cow::Borrowed(main)),
                _ => unreachable!("unexpected admin asset {path}"),
            })
            .unwrap()
        };
        let first = load(b"console.log(1);");
        let second = load(b"console.log(2);");
        assert_eq!(
            first
                .admin_assets
                .iter()
                .map(|asset| asset.path.as_str())
                .collect::<Vec<_>>(),
            ["admin/index.html", "admin/main.js"]
        );
        assert_eq!(first.admin_assets[0].digest, checksum(b"<html></html>"));
        assert_ne!(first.digest, second.digest);
    }
}
