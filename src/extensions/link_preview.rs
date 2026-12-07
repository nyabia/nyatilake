use serde::{Deserialize, Serialize};
use url::Url;

/// An offline label for links shaped like https://exact-host/prefix/123.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinkPreviewProvider {
    point: String,
    host: String,
    path_prefix: String,
    label: String,
}

impl LinkPreviewProvider {
    pub(crate) fn valid(&self) -> bool {
        self.point == "note.link-card/v1"
            && self.host.len() <= 253
            && self.host.contains('.')
            && self.host.split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            && matches!(&url::Host::parse(&self.host), Ok(url::Host::Domain(d)) if d == &self.host)
            && self.path_prefix.len() <= 80
            && self.path_prefix.starts_with('/')
            && self.path_prefix.ends_with('/')
            && self
                .path_prefix
                .trim_matches('/')
                .split('/')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
            && !self.path_prefix.contains("//")
            && super::label(&self.label)
    }

    pub(crate) fn title(&self, link: &Url) -> Option<String> {
        if link.scheme() != "https"
            || link.host_str()? != self.host
            || link.port().is_some()
            || !link.username().is_empty()
            || link.password().is_some()
            || link.query().is_some()
            || link.fragment().is_some()
        {
            return None;
        }
        let id = link.path().strip_prefix(&self.path_prefix)?;
        (id.len() <= 20 && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{} #{id}", self.label))
    }
}
