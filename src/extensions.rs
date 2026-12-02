use serde::{Deserialize, Serialize};

mod deck_widgets;
pub use deck_widgets::DeckWidget;
pub(crate) use deck_widgets::{WidgetDestination, WidgetModule, WidgetStyle, WidgetValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropertyKind {
    Boolean,
    String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyCondition {
    pub iri: String,
    pub equals: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDescriptor {
    pub id: String,
    pub digest: String,
    pub generation: i64,
    pub module_url: Option<String>,
    pub when: Option<PropertyCondition>,
    pub avatar_ears: bool,
}

impl WebDescriptor {
    pub(crate) fn decorates_avatar(&self, properties: &std::collections::BTreeMap<String, serde_json::Value>) -> bool {
        self.avatar_ears && self.when.as_ref().is_some_and(|when| properties.get(&when.iri) == Some(&when.equals))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentAction {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub url: String,
    pub protocol: String,
}

const ATTACHMENT_PROTOCOL: &str = "attachment-editor/v1";

impl AttachmentAction {
    pub fn is_supported(&self) -> bool {
        supported_editor(&self.label, &self.icon, &self.protocol, &self.url).is_some()
    }
}

fn label(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 100 && !text.chars().any(char::is_control)
}

fn supported_editor(label_text: &str, icon: &str, protocol: &str, url: &str) -> Option<url::Url> {
    if protocol != ATTACHMENT_PROTOCOL
        || !matches!(icon, "pencil" | "brush" | "palette" | "image-plus")
        || !label(label_text)
        || url.len() > 2048
        || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let authority = url.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let domain = parsed.domain()?.trim_end_matches('.');
    (domain.contains('.') && domain.split('.').all(|part| !part.is_empty())).then_some(parsed)
}

#[cfg(feature = "server")]
pub(crate) fn separate_site(app: &url::Url, editor: &url::Url) -> bool {
    let (Some(app), Some(editor_host)) = (app.host_str(), editor.domain()) else {
        return false;
    };
    if editor.scheme() != "https" || !editor.username().is_empty() || editor.password().is_some() {
        return false;
    }
    let app = app.trim_end_matches('.');
    let editor = editor_host.trim_end_matches('.');
    let Some(editor_site) = psl::domain_str(editor) else {
        return false;
    };
    let app_site = psl::domain_str(app).unwrap_or(app);
    app != editor && app_site != editor_site
}

#[cfg(feature = "server")]
mod manifest;
#[cfg(feature = "server")]
pub(crate) use manifest::{Manifest, COMPOSER, DECK_WIDGET, PRESENTATION, PROFILE};
