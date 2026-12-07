use super::note_html::HtmlInline;
#[cfg(feature = "server")]
use super::note_html::{mention_acct, HtmlBlock, HtmlBody};
use std::collections::BTreeSet;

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

/// The text of a mention label when its children carry no markup. Any rich
/// child (bold, emoji, nested link) keeps the original children untouched, so
/// the caller renders the emitter's own label instead of a rebuilt one.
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

/// Flattened text of a mention label, for reading the handle out of markup that
/// is too rich to rebuild. Rendering still keeps the original children.
pub fn inline_label(children: &[HtmlInline]) -> String {
    fn flatten(children: &[HtmlInline], text: &mut String) {
        for child in children {
            match child {
                HtmlInline::Text(value) | HtmlInline::Verbatim(value) | HtmlInline::Code(value) => {
                    text.push_str(value)
                }
                HtmlInline::Break => text.push(' '),
                HtmlInline::Emoji { name } => {
                    text.push(':');
                    text.push_str(name);
                    text.push(':');
                }
                HtmlInline::Bold(children)
                | HtmlInline::Italic(children)
                | HtmlInline::Strike(children)
                | HtmlInline::Link { children, .. }
                | HtmlInline::Mention { children, .. } => flatten(children, text),
            }
        }
    }
    let mut text = String::new();
    flatten(children, &mut text);
    text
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

/// Peer host whose cached server logo may decorate a rendered mention. A
/// resolved local account uses this instance's bundled icon instead (`None`);
/// a resolved remote account uses its own stored domain; an unresolved label
/// uses the domain it states, or none, so no domain is invented and no request
/// is made for an unknown one.
pub fn mention_logo_host(handle: Option<&str>, label: &str) -> Option<String> {
    if handle.is_some_and(|handle| !handle.contains('@')) {
        return None;
    }
    let (_, domain, _) = mention_parts(handle, label);
    let host = domain?.trim_start_matches('@').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Distinct peer hosts that may have a cached logo for the MFM mentions in
/// `text`, resolved exactly as the renderer resolves them.
#[cfg(feature = "server")]
pub fn mfm_mention_logo_hosts(
    text: &str,
    author_host: Option<&str>,
    local_domain: &str,
) -> Vec<String> {
    use nyatilake_mfm::Node;
    fn visit(
        nodes: &[Node],
        author_host: Option<&str>,
        local_domain: &str,
        hosts: &mut BTreeSet<String>,
    ) {
        for node in nodes {
            match node {
                Node::Mention(raw) => {
                    let handle = mention_acct(raw, author_host, local_domain);
                    if let Some(host) = mention_logo_host(handle.as_deref(), raw) {
                        hosts.insert(host);
                    }
                }
                Node::Bold(children)
                | Node::Italic(children)
                | Node::Strike(children)
                | Node::Small(children)
                | Node::Quote(children)
                | Node::Center(children)
                | Node::Link { children, .. }
                | Node::Function { children, .. } => {
                    visit(children, author_host, local_domain, hosts)
                }
                _ => {}
            }
        }
    }
    let mut hosts = BTreeSet::new();
    visit(
        &nyatilake_mfm::parse(text).nodes,
        author_host,
        local_domain,
        &mut hosts,
    );
    hosts.into_iter().collect()
}

/// Distinct peer hosts that may have a cached logo for the declared mentions
/// in a projected remote HTML body.
#[cfg(feature = "server")]
pub fn html_mention_logo_hosts(body: &HtmlBody) -> Vec<String> {
    fn inline(children: &[HtmlInline], hosts: &mut BTreeSet<String>) {
        for child in children {
            match child {
                HtmlInline::Mention { acct, children, .. } => {
                    let label = plain_label(children).unwrap_or_else(|| inline_label(children));
                    if let Some(host) = mention_logo_host(acct.as_deref(), &label) {
                        hosts.insert(host);
                    }
                    inline(children, hosts);
                }
                HtmlInline::Bold(children)
                | HtmlInline::Italic(children)
                | HtmlInline::Strike(children)
                | HtmlInline::Link { children, .. } => inline(children, hosts),
                _ => {}
            }
        }
    }
    fn collect(node: &HtmlBlock, hosts: &mut BTreeSet<String>) {
        match node {
            HtmlBlock::Paragraph { children } => inline(children, hosts),
            HtmlBlock::Quote { children } => {
                for child in children {
                    collect(child, hosts);
                }
            }
            HtmlBlock::List { items, .. } => {
                for item in items {
                    for child in item {
                        collect(child, hosts);
                    }
                }
            }
            HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
        }
    }
    let mut hosts = BTreeSet::new();
    for root in &body.blocks {
        collect(root, &mut hosts);
    }
    hosts.into_iter().collect()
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
        // A resolved local handle uses the bundled icon, not a peer route.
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
        assert_eq!(inline_label(&children), "@cat:blob:");
        assert_eq!(
            plain_label(&[HtmlInline::Text("@cat".into())]),
            Some("@cat".into())
        );
    }

    #[cfg(feature = "server")]
    #[test]
    fn logo_hosts_follow_the_resolved_renderer() {
        assert_eq!(
            mfm_mention_logo_hosts(
                "@cat@peer.example @friend @bird@peer.example:8481",
                Some("author.example"),
                "local.example"
            ),
            ["author.example", "peer.example", "peer.example:8481"]
        );
        assert!(mfm_mention_logo_hosts("@friend@local.example", None, "local.example").is_empty());
        // A rich label still names its account's own domain.
        assert_eq!(html_mention_logo_hosts(&mention_body()), ["peer.example"]);
    }
}
