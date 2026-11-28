use super::mention_acct;
use super::{collect_inline_text, HtmlInline, MAX_LINK_BYTES};

#[derive(Clone, Debug, Default)]
pub struct MentionTags {
    entries: std::collections::BTreeMap<String, Binding>,
    author_host: Option<String>,
    local_domain: String,
}

#[derive(Clone, Debug)]
struct Binding {
    acct: Option<String>,
    indexed: bool,
}

impl Binding {
    fn into_inline(self, url: url::Url, children: Vec<HtmlInline>) -> HtmlInline {
        let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
        let external_url = (!self.indexed
            && self.acct.as_deref().and_then(|acct| acct.split_once('@'))
                .is_some_and(|(_, host)| host.eq_ignore_ascii_case(authority)))
            .then(|| url.into());
        HtmlInline::Mention { acct: self.acct, external_url, children }
    }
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
            let entry = match known.get(href) {
                Some(acct) => Binding { acct: acct.clone(), indexed: true },
                None => Binding {
                    acct: name
                        .as_deref()
                        .and_then(|name| mention_acct(name, author_host, local_domain)),
                    indexed: false,
                },
            };
            entries.entry(href.clone()).or_insert(entry);
        }
        Self {
            entries,
            author_host: author_host.map(str::to_owned),
            local_domain: local_domain.to_owned(),
        }
    }

    fn marked(&self, profile: &url::Url, children: &[HtmlInline]) -> Option<Binding> {
        let mut label = String::new();
        collect_inline_text(children, &mut label);
        let acct = mention_acct(&label, self.author_host.as_deref(), &self.local_domain)?;
        let mut indexed = None;
        let mut declared = false;
        for entry in self.entries.values() {
            let Some(handle) = entry.acct.as_deref().filter(|handle| handle.eq_ignore_ascii_case(&acct)) else {
                continue;
            };
            declared = true;
            if entry.indexed {
                if indexed.is_some_and(|other| other != handle) {
                    return None;
                }
                indexed = Some(handle);
            }
        }
        if let Some(handle) = indexed {
            return Some(Binding { acct: Some(handle.to_owned()), indexed: true });
        }
        if declared {
            return Some(Binding { acct: Some(acct), indexed: false });
        }

        let host = &profile[url::Position::BeforeHost..url::Position::AfterPort];
        let path = profile.path();
        let name = path
            .strip_prefix("/@")
            .or_else(|| path.strip_prefix("/users/"))?;
        let (user, domain) = acct.split_once('@').unwrap_or((&acct, &self.local_domain));
        (host.eq_ignore_ascii_case(domain) && name.eq_ignore_ascii_case(user))
            .then_some(Binding { acct: Some(acct), indexed: false })
    }

    pub(super) fn project(
        &self,
        url: url::Url,
        children: Vec<HtmlInline>,
        marked: bool,
    ) -> HtmlInline {
        if let Some(binding) = self.entries.get(url.as_str()) {
            return binding.clone().into_inline(url, children);
        }
        if marked {
            if let Some(binding) = self.marked(&url, &children) {
                return binding.into_inline(url, children);
            }
        }
        HtmlInline::Link { url: url.into(), children }
    }
}
