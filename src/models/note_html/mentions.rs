use super::mention_acct;
use super::{collect_inline_text, HtmlInline, MAX_LINK_BYTES};

#[derive(Clone, Debug, Default)]
pub struct MentionTags {
    entries: std::collections::BTreeMap<String, Option<String>>,
    author_host: Option<String>,
    local_domain: String,
}

impl MentionTags {
    /// The tag href is an opaque identity, not a URL path to parse for a handle.
    pub fn declared(tags: &serde_json::Value) -> Vec<(String, Option<String>)> {
        let tags = tags
            .as_array()
            .map_or_else(|| std::slice::from_ref(tags), Vec::as_slice);
        let mut declared = Vec::new();
        for tag in tags.iter().take(256) {
            if tag["type"] != "Mention" {
                continue;
            }
            let Some(href) = tag["href"].as_str() else {
                continue;
            };
            if href.len() > MAX_LINK_BYTES || !nyatilake_mfm::is_safe_url(href) {
                continue;
            }
            let Ok(url) = url::Url::parse(href) else {
                continue;
            };
            declared.push((url.into(), tag["name"].as_str().map(str::to_owned)));
        }
        declared
    }

    /// Bind declarations into the projection map. `known` is the batch answer for
    /// accounts this instance already has (exact href lookups against local data,
    /// never the network): `Some(handle)` for one account, `None` for no account
    /// or for an href two accounts claim — the ambiguous case fails closed.
    /// A known binding outranks an inconsistent declared name; an unknown tag
    /// routes by its declared name, and an unknown nameless tag stays a label.
    /// An unqualified name is relative to `author_host`, the author's own origin.
    pub fn bind(
        declared: &[(String, Option<String>)],
        known: &std::collections::BTreeMap<String, Option<String>>,
        author_host: Option<&str>,
        local_domain: &str,
    ) -> Self {
        let mut entries = std::collections::BTreeMap::new();
        for (href, name) in declared {
            let acct = match known.get(href) {
                Some(resolved) => resolved.clone(),
                None => name
                    .as_deref()
                    .and_then(|name| mention_acct(name, author_host, local_domain)),
            };
            entries.entry(href.clone()).or_insert(acct);
        }
        Self {
            entries,
            author_host: author_host.map(str::to_owned),
            local_domain: local_domain.to_owned(),
        }
    }

    pub(super) fn marked(&self, url: &str, children: &[HtmlInline]) -> Option<String> {
        let mut label = String::new();
        collect_inline_text(children, &mut label);
        let acct = mention_acct(&label, self.author_host.as_deref(), &self.local_domain)?;
        if self
            .entries
            .values()
            .any(|bound| bound.as_ref() == Some(&acct))
        {
            return Some(acct);
        }

        let profile = url::Url::parse(url).ok()?;
        let host = &profile[url::Position::BeforeHost..url::Position::AfterPort];
        let path = profile.path();
        let name = path
            .strip_prefix("/@")
            .or_else(|| path.strip_prefix("/users/"))?;
        let (user, domain) = acct.split_once('@').unwrap_or((&acct, &self.local_domain));
        (host.eq_ignore_ascii_case(domain) && name.eq_ignore_ascii_case(user)).then_some(acct)
    }
    pub(super) fn acct(&self, href: &str) -> Option<&Option<String>> {
        self.entries.get(href)
    }
}
