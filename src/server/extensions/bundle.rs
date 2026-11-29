use crate::extensions::Manifest;
use anyhow::{ensure, Context};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, fs::File, io::Read, path::Path};

const MAX_MANIFEST: usize = 64 * 1024;
const MAX_MODULE: usize = 8 * 1024 * 1024;

pub(super) struct Bundle {
    pub manifest: Manifest,
    pub digest: String,
    pub artifacts: Vec<Artifact>,
    server: Option<usize>,
    web: Option<usize>,
}

pub(super) struct Artifact {
    pub digest: String,
    pub bytes: Cow<'static, [u8]>,
}

impl Bundle {
    pub(super) fn from_dir(root: &Path) -> anyhow::Result<Self> {
        let root = root.canonicalize().context("open package directory")?;
        let manifest = read(&root, "manifest.json", MAX_MANIFEST)?;
        Self::load(&manifest, |path| read(&root, path, MAX_MODULE).map(Cow::Owned))
    }

    pub(super) fn builtin() -> anyhow::Result<Self> {
        Self::load(include_bytes!("../../../plugins/iscat/manifest.json"), |path| {
            ensure!(path == "iscat.wasm", "unknown built-in isCat artifact: {path}");
            Ok(Cow::Borrowed(include_bytes!(concat!(env!("OUT_DIR"), "/iscat.wasm"))))
        })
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
            super::super::text_plugin::validate(&bytes, web)
                .with_context(|| format!("invalid {} module {path}", if web { "web" } else { "server" }))?;
            let index = artifacts.len();
            artifacts.push(Artifact { digest: checksum(&bytes), bytes });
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
        let digest = data_encoding::HEXLOWER.encode(&hash.finalize());
        Ok(Self { manifest, digest, artifacts, server, web })
    }

    pub(super) fn server_digest(&self) -> Option<&str> {
        self.server.map(|index| self.artifacts[index].digest.as_str())
    }

    pub(super) fn web_digest(&self) -> Option<&str> {
        self.web.map(|index| self.artifacts[index].digest.as_str())
    }
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

fn read(root: &Path, relative: &str, limit: usize) -> anyhow::Result<Vec<u8>> {
    let path = root.join(relative);
    let actual = path.canonicalize().with_context(|| format!("resolve {relative}"))?;
    ensure!(actual == path && actual.starts_with(root), "package file may not be a symlink: {relative}");
    let metadata = actual.metadata().with_context(|| format!("inspect {relative}"))?;
    ensure!(metadata.is_file() && metadata.len() <= limit as u64, "{relative} is not a regular file within the byte limit");
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(actual)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "{relative} exceeds the byte limit");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_digest_pins_exact_manifest_bytes_even_without_wasm() {
        let raw = br#"{"manifest_version":1,"id":"test.example.schema","name":"Schema","version":"1.0.0","license":"MIT","webapp":{},"federation":{"properties":[{"on":"Person","type":"boolean","iri":"https://example.test/ns#flag"}]}}"#;
        let bundle = |bytes: &[u8]| Bundle::load(bytes, |_| panic!("schema-only package must not look up a module")).unwrap();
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
        assert_eq!(action.editor().unwrap().as_str(), "https://nyabia.github.io/nyatidraw/draw/");
    }

    #[test]
    fn built_in_package_validates_both_roles_on_one_artifact() {
        let bundle = Bundle::builtin().unwrap();
        assert_eq!(bundle.manifest.id, "io.github.nyabia.iscat");
        assert_eq!(bundle.artifacts.len(), 1);
        assert!(bundle.server_digest().is_some());
        assert_eq!(bundle.server_digest(), bundle.web_digest());
    }
}
