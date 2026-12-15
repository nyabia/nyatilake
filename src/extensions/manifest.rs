use super::{
    label, supported_editor, AttachmentAction, OperationsPoint, PropertyCondition, PropertyKind,
    SERVER_STATUS_PACK,
};
use anyhow::{bail, ensure, Context};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const CAT_IRI: &str = "https://misskey-hub.net/ns#isCat";
pub(crate) const COMPOSER: &str = "composer";
pub(crate) const PRESENTATION: &str = "presentation";
pub(crate) const PROFILE: &str = "profile";
pub(crate) const DECK_WIDGET: &str = "deck-widget";
pub(crate) const LINK_PREVIEW: &str = "link-preview";
pub(crate) const SIGNUP_CAPTCHA: &str = "signup-captcha";
pub(crate) const ADMIN_PAGE: &str = "admin-page";
pub(crate) const AVATAR_DECORATIONS: &str = "avatar-decorations";
const ATTACHMENT_POINT: &str = "composer.attachment/v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub manifest_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub license: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub server: Option<Server>,
    pub webapp: Option<Webapp>,
    #[serde(default)]
    pub federation: Federation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<super::OperationsPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signup_captcha: Option<super::CaptchaProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_preview: Option<super::LinkPreviewProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_page: Option<AdminPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decorations: Option<super::avatar_decorations::Declaration>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdminPage {
    pub entry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::contracts::extension_admin::AdminTabIcon>,
    #[serde(default)]
    pub assets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Server {
    pub module: String,
    #[serde(default)]
    run: Run,
    pub when: Option<PropertyCondition>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Run {
    Inline,
    #[default]
    Worker,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Webapp {
    pub module: Option<String>,
    /// The module's display transform is safe on canonical composer output.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_note_text: bool,
    pub when: Option<PropertyCondition>,
    #[serde(default)]
    pub avatar_ears: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<WebAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widgets: Vec<WebWidget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WebWidget {
    pub id: String,
    pub label: String,
    pub module: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WebAction {
    point: String,
    label: String,
    icon: String,
    pub url: String,
    protocol: String,
}

impl WebAction {
    pub fn editor(&self) -> Option<url::Url> {
        if self.point != ATTACHMENT_POINT {
            return None;
        }
        supported_editor(&self.label, &self.icon, &self.protocol, &self.url)
    }

    pub fn into_action(self, id: String) -> AttachmentAction {
        AttachmentAction {
            id,
            label: self.label,
            icon: self.icon,
            url: self.url,
            protocol: self.protocol,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Federation {
    #[serde(default)]
    pub properties: Vec<Property>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ObjectKind {
    Person,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Property {
    pub on: ObjectKind,
    pub iri: String,
    #[serde(rename = "type")]
    pub kind: PropertyKind,
    pub label: Option<String>,
    pub term: Option<String>,
}

impl Manifest {
    pub(crate) fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        ensure!(bytes.len() <= MAX_MANIFEST_BYTES, "manifest exceeds 64 KiB");
        let manifest: Self = serde_json::from_slice(bytes).context("invalid manifest.json")?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub(crate) fn grants(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|name| name == capability)
    }

    pub fn attachment(&self) -> Option<&WebAction> {
        self.webapp.as_ref()?.actions.first()
    }

    pub(crate) fn grants_deck_widgets(&self) -> bool {
        if self.id == SERVER_STATUS_PACK {
            let point = OperationsPoint::NodeLoad;
            self.grants(point.capability()) && self.operations.contains(&point)
        } else {
            self.grants(DECK_WIDGET)
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        ensure!(self.manifest_version == 1, "unsupported manifest_version");
        ensure!(package_id(&self.id), "expected a lowercase reverse-DNS ID");
        ensure!(label(&self.name), "invalid package name");
        ensure!(
            self.version.len() <= 64 && semver::Version::parse(&self.version).is_ok(),
            "expected a SemVer version"
        );
        ensure!(
            self.license.len() <= 128 && spdx::Expression::parse(&self.license).is_ok(),
            "expected an SPDX license expression"
        );
        ensure!(
            self.server.is_some()
                || self.webapp.is_some()
                || !self.operations.is_empty()
                || self.signup_captcha.is_some()
                || self.link_preview.is_some()
                || self.admin_page.is_some()
                || self.avatar_decorations.is_some(),
            "expected a supported extension point"
        );

        let mut capabilities = HashSet::new();
        for name in &self.capabilities {
            ensure!(
                matches!(
                    name.as_str(),
                    COMPOSER
                        | DECK_WIDGET
                        | PRESENTATION
                        | PROFILE
                        | LINK_PREVIEW
                        | SIGNUP_CAPTCHA
                        | ADMIN_PAGE
                        | AVATAR_DECORATIONS
                ) || super::OperationsPoint::ALL
                    .iter()
                    .any(|p| p.capability() == name),
                "unsupported capability {name}"
            );
            ensure!(capabilities.insert(name), "duplicate capability {name}");
        }
        super::captcha_provider::validate(self)?;
        if let Some(provider) = &self.link_preview {
            ensure!(
                self.grants(LINK_PREVIEW) && provider.valid(),
                "invalid link preview declaration or capability"
            );
        }
        self.validate_admin_page()?;
        ensure!(
            self.grants(AVATAR_DECORATIONS) == self.avatar_decorations.is_some(),
            "avatar-decorations requires an avatar_decorations declaration and capability"
        );
        if let Some(declaration) = &self.avatar_decorations {
            declaration.validate()?;
        }
        let mut points = HashSet::new();
        for point in &self.operations {
            ensure!(
                points.insert(point) && self.grants(point.capability()),
                "duplicate operations point or missing capability"
            );
        }
        if self.id == SERVER_STATUS_PACK {
            ensure!(
                !self.grants(DECK_WIDGET)
                    && self.grants_deck_widgets()
                    && self.webapp.as_ref().is_some_and(|web| !web.widgets.is_empty()),
                "the server-status pack requires the node load point instead of the member deck-widget capability"
            );
        }

        let mut iris = HashSet::new();
        let mut terms = HashSet::new();
        ensure!(
            self.federation.properties.len() <= 32,
            "too many Person properties"
        );
        for p in &self.federation.properties {
            validate_property(p)?;
            ensure!(iris.insert(p.iri.as_str()), "duplicate property {}", p.iri);
            if let Some(term) = &p.term {
                ensure!(
                    terms.insert(term.as_str()),
                    "duplicate property term {term}"
                );
            }
            if let Some(text) = &p.label {
                ensure!(
                    self.grants(PROFILE) && label(text),
                    "a public profile label requires the profile capability and a valid label"
                );
            }
        }

        if let Some(server) = &self.server {
            ensure!(
                server.run == Run::Inline && self.grants(COMPOSER),
                "server requires inline run and composer capability"
            );
            ensure!(module_path(&server.module), "invalid server module path");
            self.validate_condition(server.when.as_ref())?;
        }
        if let Some(web) = &self.webapp {
            ensure!(
                web.module.is_some()
                    || web.avatar_ears
                    || !iris.is_empty()
                    || !web.actions.is_empty()
                    || !web.widgets.is_empty(),
                "empty webapp requires an action, widget, or Person declarations"
            );
            ensure!(
                web.actions.len() <= 1,
                "only one attachment action is supported per package"
            );
            if let Some(action) = web.actions.first() {
                ensure!(
                    self.grants(COMPOSER),
                    "attachment actions require the composer capability"
                );
                ensure!(
                    action.point == ATTACHMENT_POINT,
                    "unsupported webapp action point"
                );
                ensure!(
                    action.editor().is_some(),
                    "invalid attachment action label, icon, protocol, or HTTPS URL"
                );
            }
            self.validate_widgets(&web.widgets)?;
            ensure!(
                !web.local_note_text || web.module.is_some(),
                "local_note_text requires a presentation module"
            );
            if let Some(path) = &web.module {
                ensure!(module_path(path), "invalid web module path");
            }
            if web.module.is_some() || web.avatar_ears || web.when.is_some() {
                ensure!(
                    self.grants(PRESENTATION),
                    "web presentation requires the presentation capability"
                );
            }
            ensure!(
                !web.avatar_ears || web.when.is_some(),
                "avatar_ears requires a property condition"
            );
            ensure!(
                web.when.is_none() || web.module.is_some() || web.avatar_ears,
                "webapp.when has no presentation to control"
            );
            self.validate_condition(web.when.as_ref())?;
        }
        Ok(())
    }

    fn validate_admin_page(&self) -> anyhow::Result<()> {
        let Some(page) = &self.admin_page else {
            ensure!(
                !self.grants(ADMIN_PAGE),
                "admin-page capability requires an admin_page declaration"
            );
            return Ok(());
        };
        ensure!(
            self.grants(ADMIN_PAGE),
            "admin_page requires the admin-page capability"
        );
        ensure!(
            page.label.as_deref().is_none_or(label),
            "invalid admin tab label"
        );
        ensure!(
            admin_asset_path(&page.entry) && page.entry.ends_with(".html"),
            "invalid admin page entry"
        );
        ensure!(
            page.assets.len() <= 128,
            "at most 128 admin page assets are supported"
        );

        let mut paths = HashSet::new();
        ensure!(
            paths.insert(page.entry.as_str()),
            "admin page entry is duplicated"
        );
        for path in &page.assets {
            ensure!(
                admin_asset_path(path),
                "invalid admin page asset path: {path}"
            );
            ensure!(
                paths.insert(path.as_str()),
                "duplicate admin page asset: {path}"
            );
        }
        Ok(())
    }

    fn validate_widgets(&self, widgets: &[WebWidget]) -> anyhow::Result<()> {
        ensure!(
            widgets.len() <= 8,
            "at most eight widgets are supported per package"
        );
        ensure!(
            widgets.is_empty() || self.grants_deck_widgets(),
            "deck widgets require the deck-widget capability"
        );
        let mut ids = HashSet::new();
        for widget in widgets {
            let id = widget.id.as_bytes();
            let alnum = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
            ensure!(
                id.len() <= 32
                    && id.first().is_some_and(alnum)
                    && id.last().is_some_and(alnum)
                    && id.iter().all(|b| alnum(b) || *b == b'-'),
                "invalid widget ID {}",
                widget.id
            );
            ensure!(ids.insert(&widget.id), "duplicate widget ID {}", widget.id);
            ensure!(
                label(&widget.label),
                "invalid label for widget {}",
                widget.id
            );
            ensure!(
                asset_path(&widget.module, ".json"),
                "invalid module path for widget {}",
                widget.id
            );
        }
        Ok(())
    }

    fn validate_condition(&self, condition: Option<&PropertyCondition>) -> anyhow::Result<()> {
        let Some(condition) = condition else {
            return Ok(());
        };
        let Some(property) = self
            .federation
            .properties
            .iter()
            .find(|p| p.iri == condition.iri)
        else {
            bail!(
                "condition refers to an undeclared Person property: {}",
                condition.iri
            );
        };
        match (&condition.equals, property.kind) {
            (serde_json::Value::Bool(_), PropertyKind::Boolean) => Ok(()),
            (serde_json::Value::String(value), PropertyKind::String) if value.len() <= 1024 => {
                Ok(())
            }
            _ => bail!("condition has the wrong type or size for {}", property.iri),
        }
    }
}

fn package_id(id: &str) -> bool {
    id.len() <= 253
        && id.contains('.')
        && id.split('.').all(|part| {
            let good_end = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
            let bytes = part.as_bytes();
            bytes.len() <= 63
                && bytes.first().copied().is_some_and(good_end)
                && bytes.last().copied().is_some_and(good_end)
                && bytes.iter().all(|&b| good_end(b) || b == b'-')
        })
}

fn module_path(path: &str) -> bool {
    asset_path(path, ".wasm")
}

fn asset_path(path: &str, suffix: &str) -> bool {
    path.len() <= 200
        && path.ends_with(suffix)
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn admin_asset_path(path: &str) -> bool {
    (asset_path(path, ".html")
        || asset_path(path, ".css")
        || asset_path(path, ".js")
        || asset_path(path, ".wasm"))
        && !service_worker_path(path)
}

fn service_worker_path(path: &str) -> bool {
    path.split('/').any(|part| {
        matches!(
            part.to_ascii_lowercase().as_str(),
            "sw.js" | "service-worker.js" | "serviceworker.js"
        )
    })
}

fn validate_property(p: &Property) -> anyhow::Result<()> {
    let iri = &p.iri;
    ensure!(
        iri.len() <= 1024
            && !iri
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '\\'),
        "invalid property IRI"
    );
    let url = url::Url::parse(iri).context("invalid property IRI")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "expected an absolute HTTP(S) property IRI without credentials"
    );
    ensure!(
        iri.starts_with("https://") || iri.starts_with("http://"),
        "expected an absolute HTTP(S) property IRI"
    );
    if iri == CAT_IRI {
        ensure!(
            p.kind == PropertyKind::Boolean && p.term.as_deref().is_none_or(|term| term == "isCat"),
            "misskey:isCat must be Boolean with its fixed legacy term"
        );
    } else {
        let valid_alias = |name: &str, iri: &str| {
            crate::server::federation::context::validate(&serde_json::json!({
                "@context": ["https://www.w3.org/ns/activitystreams", {(name): iri}]
            }))
            .is_ok()
        };
        let probe = "_nyatilake_extension_property";
        ensure!(
            valid_alias(probe, iri)
                && (url.as_str() == iri || valid_alias(probe, url.as_str()))
                && p.term.as_deref().is_none_or(|term| valid_alias(term, iri)),
            "property redefines a protected ActivityPub IRI or term: {iri}"
        );
    }
    if let Some(term) = &p.term {
        let mut chars = term.bytes();
        ensure!(
            term.len() <= 64
                && chars
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && chars.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "invalid legacy property term"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
