use serde::{Deserialize, Serialize};

mod captcha_provider;
pub(crate) use captcha_provider::CaptchaProvider;
#[cfg(feature = "server")]
mod link_preview;
#[cfg(feature = "server")]
pub(crate) use link_preview::LinkPreviewProvider;
mod operations;
pub(crate) use operations::OperationsPoint;

pub(crate) mod avatar_decorations;
mod deck_widgets;
pub use deck_widgets::DeckWidget;
#[cfg(feature = "server")]
pub(crate) use deck_widgets::{is_server_status_widget, SERVER_STATUS_PACK};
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
    #[serde(default)]
    pub local_note_text: bool,
    pub when: Option<PropertyCondition>,
    pub avatar_ears: bool,
    #[serde(default)]
    pub avatar_decorations: bool,
}

impl WebDescriptor {
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    pub(crate) fn presents_note(
        &self,
        remote: bool,
        properties: &std::collections::BTreeMap<String, serde_json::Value>,
    ) -> bool {
        self.module_url.is_some()
            && (remote || self.local_note_text)
            && self
                .when
                .as_ref()
                .is_none_or(|when| properties.get(&when.iri) == Some(&when.equals))
    }

    pub(crate) fn decorates_avatar(
        &self,
        properties: &std::collections::BTreeMap<String, serde_json::Value>,
    ) -> bool {
        self.avatar_ears
            && self
                .when
                .as_ref()
                .is_some_and(|when| properties.get(&when.iri) == Some(&when.equals))
    }
}

#[cfg(test)]
#[test]
fn local_note_presentation_requires_a_module_opt_in_and_the_subject_property() {
    use std::collections::BTreeMap;
    let iri = "https://example.test/ns#flag";
    let subject = BTreeMap::from([(iri.to_owned(), serde_json::json!(true))]);
    let mut entry: WebDescriptor = serde_json::from_value(serde_json::json!({
        "id": "example.test.flag", "generation": 1, "digest": "abc", "module_url": "/extensions/wasm/abc",
        "when": { "iri": iri, "equals": true }, "avatar_ears": false
    })).unwrap();
    assert!(entry.presents_note(true, &subject));
    assert!(!entry.presents_note(false, &subject));
    entry.local_note_text = true;
    assert!(entry.presents_note(false, &subject));
    assert!(!entry.presents_note(false, &BTreeMap::new()));
    entry.module_url = None;
    assert!(!entry.presents_note(true, &subject));
    assert!(!entry.presents_note(false, &subject));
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
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let authority = url
        .strip_prefix("https://")?
        .split(['/', '?', '#'])
        .next()?;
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
pub(crate) use manifest::{
    Manifest, ADMIN_PAGE, AVATAR_DECORATIONS, COMPOSER, DECK_WIDGET, LINK_PREVIEW, PRESENTATION,
    PROFILE, SIGNUP_CAPTCHA,
};
