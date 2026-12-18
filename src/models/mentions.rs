use super::note_html::HtmlInline;
#[cfg(feature = "server")]
use super::note_html::{mention_acct, HtmlBlock, HtmlBody};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_NOTE_MENTIONS: usize = 32;
#[cfg(feature = "server")]
pub(crate) const MAX_DIRECT_RECIPIENTS: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionMedia {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<String, MentionAccount>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub site_icons: BTreeSet<String>,
}

impl MentionMedia {
    pub(crate) fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.site_icons.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionAccount {
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

#[cfg(any(feature = "server", test))]
pub fn mention_handles(text: &str) -> Vec<String> {
    mfm_handles(text, true)
}

pub(crate) fn reply_text_handles(text: &str) -> Vec<String> {
    if text.contains('@') {
        mfm_handles(text, false)
    } else {
        Vec::new()
    }
}

fn mfm_handles(text: &str, include_link_labels: bool) -> Vec<String> {
    use nyatilake_mfm::Node;
    fn visit(nodes: &[Node], handles: &mut BTreeSet<String>, include_link_labels: bool) {
        for node in nodes {
            match node {
                Node::Mention(handle) => {
                    handles.insert(handle.trim_start_matches('@').to_ascii_lowercase());
                }
                Node::Bold(children)
                | Node::Italic(children)
                | Node::Strike(children)
                | Node::Small(children)
                | Node::Quote(children)
                | Node::Center(children)
                | Node::Function { children, .. } => visit(children, handles, include_link_labels),
                Node::Link { children, .. } if include_link_labels => {
                    visit(children, handles, include_link_labels)
                }
                _ => {}
            }
        }
    }
    let mut handles = BTreeSet::new();
    visit(
        &nyatilake_mfm::parse(text).nodes,
        &mut handles,
        include_link_labels,
    );
    handles.into_iter().collect()
}

#[cfg(feature = "server")]
pub(crate) fn reply_mfm_handles(
    text: &str,
    author_host: Option<&str>,
    local_domain: &str,
    aliases: &std::collections::BTreeMap<String, Option<String>>,
) -> Vec<String> {
    reply_text_handles(text)
        .into_iter()
        .filter_map(|handle| mention_acct(&format!("@{handle}"), author_host, local_domain))
        .filter_map(|handle| aliases.get(&handle).cloned().unwrap_or(Some(handle)))
        .map(|handle| handle.to_ascii_lowercase())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(feature = "server")]
pub(crate) fn reply_html_handles(body: &HtmlBody) -> Vec<String> {
    fn inlines(nodes: &[HtmlInline], handles: &mut BTreeSet<String>) {
        for node in nodes {
            match node {
                HtmlInline::Mention {
                    acct: Some(acct), ..
                } => {
                    handles.insert(acct.to_ascii_lowercase());
                }
                HtmlInline::Bold(children)
                | HtmlInline::Italic(children)
                | HtmlInline::Strike(children) => inlines(children, handles),
                _ => {}
            }
        }
    }
    fn blocks(nodes: &[HtmlBlock], handles: &mut BTreeSet<String>) {
        for node in nodes {
            match node {
                HtmlBlock::Paragraph { children } => inlines(children, handles),
                HtmlBlock::Quote { children } => blocks(children, handles),
                HtmlBlock::List { items, .. } => {
                    for child in items {
                        blocks(child, handles);
                    }
                }
                HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
            }
        }
    }
    let mut handles = BTreeSet::new();
    blocks(&body.blocks, &mut handles);
    handles.into_iter().collect()
}

/// The text of a mention label when the emitter used no rich markup.
pub fn plain_label(children: &[HtmlInline]) -> Option<String> {
    let mut text = String::new();
    for child in children {
        match child {
            HtmlInline::Text(value) | HtmlInline::Verbatim(value) => text.push_str(value),
            HtmlInline::Break => text.push(' '),
            _ => return None,
        }
    }
    (!text.is_empty()).then_some(text)
}

/// Split a display label into the account name, the account's own domain, and
/// any trailing text the author wrote after the handle. A resolved handle owns
/// the domain: a local account shows none, and a remote one shows its stored
/// origin, not whatever the emitter wrote. Only an unresolved label falls back
/// to the domain stated in the label, and a label with no domain gets none.
pub fn mention_parts(
    handle: Option<&str>,
    label: &str,
) -> (String, Option<String>, Option<String>) {
    let label = label.trim();
    let (handle_user, handle_domain) = match handle.and_then(|handle| handle.split_once('@')) {
        Some((user, domain)) if !domain.is_empty() => (user, Some(domain)),
        _ => ("", None),
    };
    let shown = label.strip_prefix('@').unwrap_or(label);
    let end = shown.find(char::is_whitespace).unwrap_or(shown.len());
    let token = shown.get(..end).unwrap_or_default();
    let suffix = shown
        .get(end..)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let (label_user, label_domain) = match token.split_once('@') {
        Some((user, domain)) if !domain.is_empty() => (user, Some(domain)),
        _ => (token, None),
    };
    let user = if label_user.is_empty() {
        handle_user
    } else {
        label_user
    };
    if user.is_empty() {
        return (label.to_owned(), None, None);
    }
    let domain = if handle.is_some() {
        handle_domain
    } else {
        label_domain
    };
    (
        format!("@{user}"),
        domain.map(|domain| format!("@{domain}")),
        suffix.map(str::to_owned),
    )
}

#[cfg(any(feature = "server", test))]
fn mention_logo_host(handle: Option<&str>, label: &str) -> Option<String> {
    let host = if let Some(handle) = handle {
        handle.split_once('@')?.1
    } else {
        let token = label
            .trim_start()
            .strip_prefix('@')
            .unwrap_or(label.trim_start());
        let (user, domain) = token.split_whitespace().next()?.split_once('@')?;
        if user.is_empty() {
            return None;
        }
        domain
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(feature = "server")]
#[derive(Default)]
pub(crate) struct MentionTargets {
    pub accounts: BTreeMap<String, String>,
    pub hosts: BTreeSet<String>,
}

#[cfg(feature = "server")]
impl MentionTargets {
    pub fn mfm(
        text: &str,
        author_host: Option<&str>,
        local_domain: &str,
        aliases: Option<&BTreeMap<String, Option<String>>>,
    ) -> Self {
        let mut targets = Self::default();
        if !text.contains('@') {
            return targets;
        }
        for token in mfm_handles(text, false) {
            let Some(handle) = mention_acct(&format!("@{token}"), author_host, local_domain) else {
                continue;
            };
            targets.insert_handle(&handle, aliases);
        }
        targets
    }

    pub fn html(body: &HtmlBody, aliases: Option<&BTreeMap<String, Option<String>>>) -> Self {
        type Aliases<'a> = Option<&'a BTreeMap<String, Option<String>>>;

        fn inlines(children: &[HtmlInline], aliases: Aliases<'_>, targets: &mut MentionTargets) {
            for child in children {
                match child {
                    HtmlInline::Mention {
                        acct: Some(acct), ..
                    } => targets.insert_handle(acct, aliases),
                    HtmlInline::Mention {
                        acct: None,
                        children,
                        ..
                    } => {
                        if let Some(host) =
                            plain_label(children).and_then(|label| mention_logo_host(None, &label))
                        {
                            targets.hosts.insert(host);
                        }
                    }
                    HtmlInline::Bold(children)
                    | HtmlInline::Italic(children)
                    | HtmlInline::Strike(children) => inlines(children, aliases, targets),
                    _ => {}
                }
            }
        }
        fn blocks(children: &[HtmlBlock], aliases: Aliases<'_>, targets: &mut MentionTargets) {
            for child in children {
                match child {
                    HtmlBlock::Paragraph { children } => inlines(children, aliases, targets),
                    HtmlBlock::Quote { children } => blocks(children, aliases, targets),
                    HtmlBlock::List { items, .. } => {
                        for item in items {
                            blocks(item, aliases, targets);
                        }
                    }
                    HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
                }
            }
        }
        let mut targets = Self::default();
        blocks(&body.blocks, aliases, &mut targets);
        targets
    }

    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.hosts.is_empty()
    }

    fn insert_handle(&mut self, key: &str, aliases: Option<&BTreeMap<String, Option<String>>>) {
        let handle = match aliases.and_then(|map| map.get(key)) {
            Some(Some(handle)) => handle.as_str(),
            Some(None) => return,
            None => key,
        };
        self.accounts.insert(key.to_owned(), handle.to_owned());
        if let Some(host) = mention_logo_host(Some(handle), "") {
            self.hosts.insert(host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note_html::mentions::MentionTags;
    use serde_json::json;

    fn mention_body() -> HtmlBody {
        let tags = json!([
            {"type": "Mention", "href": "https://peer.example/users/opaque", "name": "@cat@peer.example"},
        ]);
        let tags = MentionTags::bind(
            &MentionTags::declared(&tags),
            &std::collections::BTreeMap::new(),
            Some("author.example"),
            "local.example",
        );
        let base = url::Url::parse("https://author.example/notes/1").unwrap();
        HtmlBody::parse(
            "<p><b>@cat@peer.example</b> hi <a class=\"mention\" href=\"https://peer.example/users/opaque\">@Haru@peer.example</a></p>",
            &base,
            |_| false,
            &tags,
        )
        .expect("projection")
    }

    #[test]
    fn direct_mentions_follow_the_rendered_mfm_and_keep_the_authority() {
        let text = "@Reader **@cat@art.example** @reader @bird@localhost:8181. `@ignored` <plain>@ignored2</plain> name@email.test";
        assert_eq!(
            mention_handles(text),
            ["bird@localhost:8181", "cat@art.example", "reader"]
        );
        assert!(mention_handles("@friend@").is_empty());
    }

    #[test]
    fn reply_defaults_prefer_bound_mentions_without_copying_profile_links() {
        let aliases = std::collections::BTreeMap::from([
            (
                "label@author.example".to_owned(),
                Some("remote@canonical.example".to_owned()),
            ),
            ("conflict@author.example".to_owned(), None),
        ]);
        assert_eq!(
            reply_mfm_handles(
                "@label @conflict @reader@local.example [@link@peer.example](https://peer.example/@link) `@code`",
                Some("author.example"),
                "local.example",
                &aliases,
            ),
            ["reader", "remote@canonical.example"],
        );
        let body = mention_body();
        assert_eq!(reply_html_handles(&body), ["cat@peer.example"]);
    }

    #[test]
    fn labels_separate_name_and_own_domain() {
        assert_eq!(
            mention_parts(Some("cat@peer.example"), "@cat@peer.example"),
            ("@cat".into(), Some("@peer.example".into()), None)
        );
        assert_eq!(
            mention_parts(Some("cat@peer.example"), "@cat@peer.example (bot)"),
            (
                "@cat".into(),
                Some("@peer.example".into()),
                Some("(bot)".into())
            )
        );
        // A label that omits the domain still shows the resolved one.
        assert_eq!(
            mention_parts(Some("cat@peer.example"), "@cat"),
            ("@cat".into(), Some("@peer.example".into()), None)
        );
        assert_eq!(
            mention_parts(Some("cat@peer.example"), "cat@peer.example"),
            ("@cat".into(), Some("@peer.example".into()), None)
        );
        // A resolved local account shows no domain, even if the label states one.
        assert_eq!(
            mention_parts(Some("friend"), "@friend"),
            ("@friend".into(), None, None)
        );
        assert_eq!(
            mention_parts(Some("friend"), "@friend@other.example"),
            ("@friend".into(), None, None)
        );
        assert_eq!(
            mention_parts(Some("Friend@Local.Example"), "@Friend@Local.Example"),
            ("@Friend".into(), Some("@Local.Example".into()), None)
        );
        // An unresolved label keeps its text whole and invents no domain.
        assert_eq!(
            mention_parts(None, "@unknown"),
            ("@unknown".into(), None, None)
        );
        assert_eq!(
            mention_parts(None, "@cat@peer.example"),
            ("@cat".into(), Some("@peer.example".into()), None)
        );
        assert_eq!(
            mention_parts(Some("friend@author.example"), "Friend"),
            ("@Friend".into(), Some("@author.example".into()), None)
        );
    }

    #[test]
    fn only_a_known_domain_names_a_logo_host() {
        // Local mentions have no separate site domain.
        assert_eq!(mention_logo_host(Some("friend"), "@friend"), None);
        assert_eq!(
            mention_logo_host(Some("cat@peer.example"), "@cat"),
            Some("peer.example".into())
        );
        // A resolved handle outranks an inconsistent label domain.
        assert_eq!(
            mention_logo_host(Some("cat@peer.example"), "@cat@other.example"),
            Some("peer.example".into())
        );
        assert_eq!(
            mention_logo_host(None, "@cat@peer.example").as_deref(),
            Some("peer.example")
        );
        // No domain stated, no domain invented.
        assert_eq!(mention_logo_host(None, "@unknown"), None);
        assert_eq!(mention_logo_host(None, ""), None);
    }

    #[test]
    fn rich_labels_keep_their_markup() {
        let children = vec![
            HtmlInline::Text("@cat".into()),
            HtmlInline::Emoji {
                name: "blob".into(),
            },
        ];
        assert_eq!(plain_label(&children), None);
        assert_eq!(
            plain_label(&[HtmlInline::Text("@cat".into())]),
            Some("@cat".into())
        );
    }

    #[cfg(feature = "server")]
    #[test]
    fn mention_targets_follow_interactive_body_nodes_and_bound_identities() {
        let aliases = BTreeMap::from([
            (
                "cat@peer.example".into(),
                Some("Cat@canonical.example".into()),
            ),
            ("conflict@author.example".into(), None),
        ]);
        let mfm = MentionTargets::mfm(
            "@cat@peer.example @friend @local@local.example @conflict [@inside](https://peer.example) `@code`",
            Some("author.example"),
            "local.example",
            Some(&aliases),
        );
        assert_eq!(
            mfm.accounts,
            BTreeMap::from([
                ("cat@peer.example".into(), "Cat@canonical.example".into()),
                (
                    "friend@author.example".into(),
                    "friend@author.example".into()
                ),
                ("local".into(), "local".into()),
            ]),
        );
        assert_eq!(
            mfm.hosts,
            BTreeSet::from(["author.example".into(), "canonical.example".into()]),
        );

        let html = MentionTargets::html(&mention_body(), None);
        assert_eq!(
            html.accounts,
            BTreeMap::from([("cat@peer.example".into(), "cat@peer.example".into())]),
        );
        assert_eq!(html.hosts, BTreeSet::from(["peer.example".into()]));
    }
}
