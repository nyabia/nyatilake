use serde::{Deserialize, Serialize};

pub(crate) const PRESENTATION_KEY: &str = "avatar-decoration-image";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Preset {
    GoldRing,
    MintRing,
}

impl Preset {
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::GoldRing => "gold-ring",
            Self::MintRing => "mint-ring",
        }
    }

    pub(crate) fn from_id(value: &str) -> Option<Self> {
        match value {
            "gold-ring" => Some(Self::GoldRing),
            "mint-ring" => Some(Self::MintRing),
            _ => None,
        }
    }

    #[cfg(feature = "server")]
    pub(crate) fn image_path(self) -> String {
        format!("/avatar-decoration/preset/{}", self.id())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub presets: Vec<Preset>,
    pub selected: Option<Preset>,
    pub published: bool,
}

#[cfg(feature = "server")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declaration {
    #[serde(default)]
    pub presets: Vec<Preset>,
    #[serde(default)]
    pub peers: Vec<String>,
}

#[cfg(feature = "server")]
impl Declaration {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        use anyhow::{ensure, Context};
        use std::collections::HashSet;

        ensure!(
            self.presets.len() <= 2,
            "too many avatar decoration presets"
        );
        let mut seen = HashSet::new();
        ensure!(
            self.presets.iter().all(|preset| seen.insert(preset)),
            "duplicate avatar decoration preset"
        );
        ensure!(
            self.peers.len() <= 16,
            "too many avatar decoration peer origins"
        );
        let mut seen = HashSet::new();
        for peer in &self.peers {
            let url = url::Url::parse(peer).context("invalid avatar decoration peer origin")?;
            let domain = url.domain().unwrap_or_default();
            ensure!(
                url.scheme() == "https"
                    && url.origin().ascii_serialization() == *peer
                    && domain.contains('.')
                    && !domain.ends_with('.')
                    && seen.insert(peer),
                "expected a unique, canonical HTTPS avatar decoration peer origin"
            );
        }
        Ok(())
    }
}
