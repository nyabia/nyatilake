use super::{
    collect_inline_text, mention_acct, HtmlInline, MAX_LINK_BYTES, MAX_NODES, MAX_NOTE_HTML_BYTES,
};
use std::collections::BTreeMap;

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
            && self
                .acct
                .as_deref()
                .and_then(|acct| acct.split_once('@'))
                .is_some_and(|(_, host)| host.eq_ignore_ascii_case(authority)))
        .then(|| url.into());
        HtmlInline::Mention {
            acct: self.acct,
            external_url,
            children,
        }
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
                Some(acct) => Binding {
                    acct: acct.clone(),
                    indexed: true,
                },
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

    /// Use the emitter's real HTML mention anchor for guests when its declared
    /// MFM target is not stored here. The tag's href identifies the actor, not
    /// necessarily a browser page; it is never used as a URL fallback by itself.
    pub fn mfm_profile_urls(&self, html: &str) -> BTreeMap<String, String> {
        if html.is_empty() || html.len() > MAX_NOTE_HTML_BYTES {
            return BTreeMap::new();
        }
        let mut candidates = BTreeMap::new();
        for binding in self.entries.values() {
            let Some(acct) = binding.acct.as_deref().filter(|acct| acct.contains('@')) else {
                continue;
            };
            candidates
                .entry(acct.to_ascii_lowercase())
                .and_modify(|slot| *slot = None)
                .or_insert_with(|| (!binding.indexed).then_some(None::<url::Url>));
        }
        if !candidates.values().any(Option::is_some) {
            return BTreeMap::new();
        }

        let document = scraper::Html::parse_fragment(html);
        for (index, node) in document.root_element().descendants().enumerate() {
            if index == MAX_NODES {
                return BTreeMap::new();
            }
            let Some(anchor) = scraper::ElementRef::wrap(node).filter(|anchor| {
                anchor.value().name() == "a"
                    && anchor.value().classes().any(|class| class == "mention")
            }) else {
                continue;
            };
            let label: String = anchor.text().collect();
            let Some(acct) = mention_acct(&label, self.author_host.as_deref(), &self.local_domain)
            else {
                continue;
            };
            let Some(slot @ Some(_)) = candidates.get_mut(&acct) else {
                continue;
            };
            let Some(href) = anchor
                .value()
                .attr("href")
                .filter(|href| href.len() <= MAX_LINK_BYTES && nyatilake_mfm::is_safe_url(href))
            else {
                continue;
            };
            let Ok(url) = url::Url::parse(href) else {
                continue;
            };
            let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
            if !acct
                .split_once('@')
                .is_some_and(|(_, host)| host.eq_ignore_ascii_case(authority))
            {
                continue;
            }
            match slot {
                Some(None) => *slot = Some(Some(url)),
                Some(Some(previous)) if *previous != url => *slot = None,
                _ => {}
            }
        }
        candidates
            .into_iter()
            .filter_map(|(acct, url)| Some((acct, url.flatten()?.into())))
            .collect()
    }

    fn marked(&self, profile: &url::Url, children: &[HtmlInline]) -> Option<Binding> {
        let mut label = String::new();
        collect_inline_text(children, &mut label);
        let authority = &profile[url::Position::BeforeHost..url::Position::AfterPort];
        // For a marked bare label the profile host disambiguates declared handles;
        // an unrecognized third-party URL alone is not evidence of an account.
        let name = label.split_whitespace().next()?;
        let candidate = mention_acct(name, Some(authority), &self.local_domain)?;
        if let Some(entry) = self
            .entries
            .values()
            .filter(|entry| {
                entry
                    .acct
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&candidate))
            })
            .max_by_key(|entry| entry.indexed)
        {
            return Some(entry.clone());
        }

        let candidate = mention_acct(&label, self.author_host.as_deref(), &self.local_domain)?;
        let path = profile.path();
        let name = path
            .strip_prefix("/@")
            .or_else(|| path.strip_prefix("/users/"))?;
        let (user, domain) = candidate
            .split_once('@')
            .unwrap_or((&candidate, &self.local_domain));
        (authority.eq_ignore_ascii_case(domain) && name.eq_ignore_ascii_case(user)).then_some(
            Binding {
                acct: Some(candidate),
                indexed: false,
            },
        )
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
        HtmlInline::Link {
            url: url.into(),
            children,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mfm_uses_a_matching_web_anchor_only_for_unindexed_declared_mentions() {
        let tag = json!({
            "type": "Mention",
            "href": "https://peer.example/users/opaque-132",
            "name": "@haru@peer.example",
        });
        let declared = MentionTags::declared(&tag);
        let tags = MentionTags::bind(
            &declared,
            &BTreeMap::new(),
            Some("author.example"),
            "local.example",
        );
        let good =
            r#"<a href="https://peer.example/@haru" class="u-url mention">@Haru@Peer.Example</a>"#;
        assert_eq!(
            tags.mfm_profile_urls(good),
            BTreeMap::from([(
                "haru@peer.example".into(),
                "https://peer.example/@haru".into()
            )])
        );
        for html in [
            "",
            r#"<a class="mention" href="https://other.example/@haru">@haru@peer.example</a>"#,
            r#"<a class="mention" href="javascript:alert(1)">@haru@peer.example</a>"#,
            r#"<a class="mention" href="https://peer.example/@cat">@cat@peer.example</a>"#,
            r#"<a href="https://peer.example/@haru">@haru@peer.example</a>"#,
        ] {
            assert!(tags.mfm_profile_urls(html).is_empty(), "{html}");
        }
        let conflict =
            r#"<a class="mention" href="https://peer.example/other">@haru@peer.example</a>"#;
        assert!(tags
            .mfm_profile_urls(&format!("{good}{conflict}"))
            .is_empty());
        assert!(MentionTags::default().mfm_profile_urls(good).is_empty());
        let known = BTreeMap::from([(declared[0].0.clone(), Some("Haru@peer.example".into()))]);
        assert!(
            MentionTags::bind(&declared, &known, Some("author.example"), "local.example")
                .mfm_profile_urls(good)
                .is_empty()
        );
    }
}
