//! Typed projection of remote HTML notes and profile summaries.
//!
//! Remote notes keep their original ActivityPub `content` HTML. Display does not run that
//! HTML through MFM and never injects it raw: the server parses it once with the html5ever
//! tree parser and projects the permitted subset onto the nodes below. Dioxus escapes text
//! and attribute values when the UI renders them, and only validated absolute `http(s)`
//! destinations survive as links. Active content, styling and non-emoji images are dropped.
//! Parsing is bounded by size, depth and node budgets; a note that exceeds a budget keeps
//! the existing plain-text rendering instead of a typed body.

#[cfg(feature = "server")]
pub(crate) mod mentions;
#[cfg(feature = "server")]
mod quote_excerpt;
mod quote_literals;
#[cfg(feature = "server")]
pub(crate) mod text;
#[cfg(feature = "server")]
use super::emoji::{is_emoji_name, local_emoji_name, visit_emoji_shortcodes};
#[cfg(feature = "server")]
use mentions::MentionTags;

use serde::{Deserialize, Serialize};

/// Receive and hydration bound conversion of untrusted note HTML independently of its plain text.
#[cfg(feature = "server")]
const MAX_NOTE_HTML_BYTES: usize = 256 * 1024;
#[cfg(feature = "server")]
const MAX_SUMMARY_HTML_BYTES: usize = 100_000;
/// Largest projected tree accepted from one note.
#[cfg(feature = "server")]
const MAX_NODES: usize = 2_048;
/// Deepest element nesting traversed.
#[cfg(feature = "server")]
const MAX_DEPTH: usize = 64;
/// Longest link destination accepted, matching the emoji tag icon limit.
#[cfg(feature = "server")]
const MAX_LINK_BYTES: usize = 2_048;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HtmlBody {
    pub blocks: Vec<HtmlBlock>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HtmlBlock {
    Paragraph {
        children: Vec<HtmlInline>,
    },
    Quote {
        children: Vec<HtmlBlock>,
    },
    List {
        ordered: bool,
        items: Vec<Vec<HtmlBlock>>,
    },
    Code {
        text: String,
    },
    /// Rejected quote fallback: the source link the server appended to the plain text,
    /// kept as an explicit node so the typed body does not lose it.
    Source {
        url: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HtmlInline {
    Text(String),
    /// Display the literal label, but never offer it to a presentation module.
    #[serde(skip)]
    Verbatim(String),
    Break,
    Bold(Vec<HtmlInline>),
    Italic(Vec<HtmlInline>),
    Strike(Vec<HtmlInline>),
    Code(String),
    Emoji {
        name: String,
    },
    Link {
        url: String,
        children: Vec<HtmlInline>,
    },
    /// A source-declared mention. Without a bound or declared handle it stays a label.
    Mention {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acct: Option<String>,
        /// The original validated anchor for guests when the remote actor is not indexed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        external_url: Option<String>,
        children: Vec<HtmlInline>,
    },
}

/// Normalizes a declared mention name (`@user`, `@user@host`) into the handle our
/// profile route accepts: bare `user` for this instance, lowercase `user@host`
/// (optionally `:port`) otherwise. An unqualified name is relative to the note
/// author's origin, the only instance that can resolve it without a lookup.
/// Validation uses the MFM mention grammar, so a rendered mention is exactly a
/// mention MFM would have parsed. `None` rejects malformed or absent
/// declarations; callers keep the label as text.
pub fn mention_acct(raw: &str, author_host: Option<&str>, local_domain: &str) -> Option<String> {
    let name = raw.trim().strip_prefix('@')?;
    let acct = name.to_ascii_lowercase();
    if !nyatilake_mfm::is_valid_acct(&acct) {
        return None;
    }
    let local_domain = local_domain.to_ascii_lowercase();
    // An explicit host (ours or any other) is a complete answer on its own.
    let (acct, explicit_host) = match acct.split_once('@') {
        Some((user, host)) if !local_domain.is_empty() && host == local_domain => {
            (user.to_owned(), true)
        }
        Some((_, _)) => (acct, true),
        None => (acct, false),
    };
    if explicit_host || author_host.is_none() {
        return Some(acct);
    }
    let host = author_host?;
    if host.eq_ignore_ascii_case(&local_domain) {
        return Some(acct);
    }
    Some(format!("{acct}@{}", host.to_ascii_lowercase()))
}

impl HtmlBody {
    /// Absolute destinations of links inside the projected document, in document order,
    /// without duplicates. The `Source` fallback is excluded: it names the original note,
    /// not a destination of the message.
    pub fn link_urls(&self) -> Vec<String> {
        let mut urls = Vec::new();
        for block in &self.blocks {
            block.collect_links(&mut urls);
        }
        urls
    }
}

impl HtmlBlock {
    fn collect_links(&self, urls: &mut Vec<String>) {
        let nested: &[HtmlBlock] = match self {
            Self::Paragraph { children } => {
                for child in children {
                    child.collect_links(urls);
                }
                return;
            }
            Self::Quote { children } => children,
            Self::List { items, .. } => {
                for item in items {
                    for block in item {
                        block.collect_links(urls);
                    }
                }
                return;
            }
            Self::Code { .. } | Self::Source { .. } => return,
        };
        for block in nested {
            block.collect_links(urls);
        }
    }
}

impl HtmlInline {
    fn collect_links(&self, urls: &mut Vec<String>) {
        let children: &[HtmlInline] = match self {
            Self::Link { url, children } => {
                if !urls.iter().any(|seen| seen == url) {
                    urls.push(url.clone());
                }
                children
            }
            // A mention routes inside the app, not to an external destination.
            Self::Mention { children, .. } => children,
            Self::Bold(children) | Self::Italic(children) | Self::Strike(children) => children,
            Self::Text(_)
            | Self::Verbatim(_)
            | Self::Break
            | Self::Code(_)
            | Self::Emoji { .. } => return,
        };
        for child in children {
            child.collect_links(urls);
        }
    }
}

#[cfg(feature = "server")]
impl HtmlBody {
    /// Project retained remote HTML onto the permitted subset. `base` is the note's stored
    /// object URI and resolves relative hrefs; `verified` reports whether a remote `Emoji`
    /// tag for that name was validated against the note author; `mentions` are the note's
    /// declared `Mention` tags, whose anchors become [`HtmlInline::Mention`] instead of
    /// ordinary links. `None` means: keep the existing plain-text rendering.
    pub fn parse(
        html: &str,
        base: &url::Url,
        verified: impl Fn(&str) -> bool,
        mentions: &MentionTags,
    ) -> Option<Self> {
        if html.len() > MAX_NOTE_HTML_BYTES {
            return None;
        }
        Self::project(html, Some(base), verified, mentions)
    }

    /// Summaries keep formatting but have no verified links, mentions or emoji.
    pub(crate) fn summary(html: &str, limit: usize) -> Option<Self> {
        if html.len() > MAX_SUMMARY_HTML_BYTES || !html.contains('<') {
            return None;
        }
        let body = Self::project(html, None, |_| false, &MentionTags::default())?;
        let excerpt = body.static_excerpt(limit);
        (!excerpt.blocks.is_empty()).then_some(excerpt)
    }

    fn project(
        html: &str,
        base: Option<&url::Url>,
        verified: impl Fn(&str) -> bool,
        mentions: &MentionTags,
    ) -> Option<Self> {
        if html.is_empty() {
            return None;
        }
        let document = scraper::Html::parse_fragment(html);
        let mut parser = Projector {
            base,
            verified: &verified,
            mentions,
            budget: MAX_NODES,
        };
        // Fragment parsing retains a synthetic `html` (or `body`) wrapper around the
        // supplied content; it is not note content and must not flatten its children.
        let root = document.tree.root();
        let top: Vec<NodeRef<'_, Node>> = root.children().collect();
        let children: Box<dyn Iterator<Item = NodeRef<'_, Node>>> = match top.as_slice() {
            [wrapper]
                if wrapper.value().as_element().is_some_and(|element| {
                    matches!(element.name.local.as_str(), "html" | "body")
                }) =>
            {
                Box::new(wrapper.children())
            }
            _ => Box::new(top.into_iter()),
        };
        let blocks = parser
            .blocks(children, 1)
            .filter(|blocks| !blocks.is_empty())?;
        Some(Self { blocks })
    }
}

#[cfg(feature = "server")]
use ego_tree::NodeRef;
#[cfg(feature = "server")]
use scraper::Node;

#[cfg(feature = "server")]
struct Projector<'a> {
    base: Option<&'a url::Url>,
    verified: &'a dyn Fn(&str) -> bool,
    mentions: &'a MentionTags,
    budget: usize,
}

/// Containers whose children survive as blocks, but whose own semantics are not rendered.
#[cfg(feature = "server")]
const BLOCK_WRAPPERS: &[&str] = &[
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "aside",
    "nav",
    "figure",
    "figcaption",
    "center",
    "details",
    "summary",
    "table",
    "tbody",
    "thead",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "dl",
    "dt",
    "dd",
    "fieldset",
];

/// Dropped together with their subtree: active or non-content elements.
#[cfg(feature = "server")]
const DROPPED: &[&str] = &[
    "script", "style", "noscript", "template", "iframe", "object", "embed", "form", "input",
    "button", "select", "textarea", "option", "video", "audio", "source", "track", "canvas", "svg",
    "map", "area", "picture", "head", "meta", "title", "link", "base",
];

#[cfg(feature = "server")]
impl Projector<'_> {
    fn spend(&mut self, nodes: usize) -> Option<()> {
        (self.budget >= nodes).then(|| self.budget -= nodes)
    }

    fn flush(&mut self, inline: &mut Vec<HtmlInline>, blocks: &mut Vec<HtmlBlock>) -> Option<()> {
        if inline.is_empty() {
            return Some(());
        }
        self.spend(1)?;
        blocks.push(HtmlBlock::Paragraph {
            children: std::mem::take(inline),
        });
        Some(())
    }

    /// Appends text split at verified custom emoji shortcodes. Misskey
    /// serializes MFM emoji as literal `\u200b:name:\u200b` inside `content`
    /// HTML, so token boundaries are the shared shortcode grammar; a token that
    /// is not backed by a validated `Emoji` tag stays literal and its closing
    /// colon does not open another token. Code text never reaches here.
    fn append_text(&mut self, value: &str, output: &mut Vec<HtmlInline>) -> Option<()> {
        let mut written = 0;
        let mut exhausted = false;
        visit_emoji_shortcodes(value, |start, name| {
            if exhausted || !(self.verified)(name) {
                return;
            }
            if start > written && self.spend(1).is_none() {
                exhausted = true;
                return;
            }
            if start > written {
                output.push(HtmlInline::Text(value[written..start].to_owned()));
            }
            if self.spend(1).is_none() {
                exhausted = true;
                return;
            }
            output.push(HtmlInline::Emoji {
                name: name.to_owned(),
            });
            written = start + name.len() + 2;
        });
        if exhausted {
            return None;
        }
        if written < value.len() {
            self.spend(1)?;
            output.push(HtmlInline::Text(value[written..].to_owned()));
        }
        Some(())
    }

    /// Literal text of a subtree in document order, with no interpretation: emoji
    /// shortcodes and URLs stay exactly as written.
    fn text_of(&mut self, node: NodeRef<'_, Node>) -> Option<String> {
        let mut text = String::new();
        let mut queue: Vec<NodeRef<'_, Node>> = node.children().rev().collect();
        while let Some(child) = queue.pop() {
            match child.value() {
                Node::Text(value) => {
                    self.spend(1)?;
                    text.push_str(value);
                }
                Node::Element(el) if !DROPPED.contains(&el.name()) => {
                    queue.extend(child.children().rev())
                }
                _ => {}
            }
        }
        Some(text)
    }

    fn blocks<'tree>(
        &mut self,
        children: impl Iterator<Item = NodeRef<'tree, Node>>,
        depth: usize,
    ) -> Option<Vec<HtmlBlock>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut blocks: Vec<HtmlBlock> = Vec::new();
        let mut inline: Vec<HtmlInline> = Vec::new();
        for child in children {
            let element = match child.value() {
                Node::Text(value) if !value.trim().is_empty() => {
                    self.append_text(value, &mut inline)?;
                    continue;
                }
                Node::Element(element) => element,
                _ => continue,
            };
            let name: &str = &element.name.local;
            let nested: Vec<HtmlBlock> = match name {
                "p" => vec![HtmlBlock::Paragraph {
                    children: self.inlines(child.children(), depth + 1)?,
                }],
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let children = self.inlines(child.children(), depth + 1)?;
                    wrap_paragraph(children)
                }
                "blockquote" => vec![HtmlBlock::Quote {
                    children: self.blocks(child.children(), depth + 1)?,
                }],
                "ul" | "ol" => {
                    let mut items = Vec::new();
                    for item in child.children() {
                        if item
                            .value()
                            .as_element()
                            .is_none_or(|item| item.name.local.as_str() != "li")
                        {
                            continue;
                        }
                        items.push(self.blocks(item.children(), depth + 1)?);
                    }
                    vec![HtmlBlock::List {
                        ordered: name == "ol",
                        items,
                    }]
                }
                "pre" => {
                    let text = self.text_of(child)?;
                    self.spend(1)?;
                    vec![HtmlBlock::Code { text }]
                }
                "img" => {
                    if let Some(node) = self.emoji(child) {
                        self.spend(1)?;
                        inline.push(node);
                    }
                    Vec::new()
                }
                "br" | "hr" => {
                    self.spend(1)?;
                    inline.push(HtmlInline::Break);
                    Vec::new()
                }
                _ if DROPPED.contains(&name) => Vec::new(),
                _ if BLOCK_WRAPPERS.contains(&name) => self.blocks(child.children(), depth + 1)?,
                _ => {
                    // Emphasis, code, inline wrappers and unknown inline elements keep
                    // their own projection even when they appear at block level.
                    let nodes = self.inline_node(child, depth + 1)?;
                    inline.extend(nodes);
                    Vec::new()
                }
            };
            if !nested.is_empty() {
                self.flush(&mut inline, &mut blocks)?;
                blocks.extend(nested);
            }
        }
        self.flush(&mut inline, &mut blocks)?;
        Some(blocks)
    }

    fn inlines<'tree>(
        &mut self,
        children: impl Iterator<Item = NodeRef<'tree, Node>>,
        depth: usize,
    ) -> Option<Vec<HtmlInline>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut output = Vec::new();
        for child in children {
            match child.value() {
                Node::Text(value) => self.append_text(value, &mut output)?,
                Node::Element(_) => output.extend(self.inline_node(child, depth + 1)?),
                _ => {}
            }
        }
        Some(output)
    }

    /// Projects one element in inline position. Dropped and unprojected elements keep
    /// their children; images that are not emoji disappear entirely.
    fn inline_node(&mut self, child: NodeRef<'_, Node>, depth: usize) -> Option<Vec<HtmlInline>> {
        let element = child.value().as_element()?;
        let name: &str = &element.name.local;
        if DROPPED.contains(&name) {
            return Some(Vec::new());
        }
        let node = match name {
            "br" => {
                self.spend(1)?;
                Some(HtmlInline::Break)
            }
            "b" | "strong" => Some(HtmlInline::Bold(self.inlines(child.children(), depth + 1)?)),
            "i" | "em" => Some(HtmlInline::Italic(
                self.inlines(child.children(), depth + 1)?,
            )),
            "del" | "s" | "strike" => Some(HtmlInline::Strike(
                self.inlines(child.children(), depth + 1)?,
            )),
            "code" | "kbd" | "samp" | "var" | "tt" => {
                let text = self.text_of(child)?;
                self.spend(1)?;
                Some(HtmlInline::Code(text))
            }
            "a" => match self.link(child) {
                Some(url) => {
                    let children = self.inlines(child.children(), depth + 1)?;
                    self.spend(1)?;
                    Some(self.anchor(child, url, children))
                }
                None => None,
            },
            "img" => self.emoji(child),
            _ => None,
        };
        let mut output = Vec::new();
        match node {
            Some(node) => output.push(node),
            None if name == "img" => {}
            None if BLOCK_WRAPPERS.contains(&name) => {
                for block in self.blocks(child.children(), depth + 1)? {
                    self.spend(1)?;
                    output.push(block_into_inline(block));
                }
            }
            None => output.extend(self.inlines(child.children(), depth + 1)?),
        }
        Some(output)
    }

    fn anchor(
        &self,
        node: NodeRef<'_, Node>,
        url: url::Url,
        children: Vec<HtmlInline>,
    ) -> HtmlInline {
        // Misskey emits a profile URL here, but an opaque actor ID in tag.href.
        let marked = node
            .value()
            .as_element()
            .and_then(|el| el.attr("class"))
            .is_some_and(|classes| {
                classes
                    .split_ascii_whitespace()
                    .any(|class| class == "mention")
            });
        self.mentions.project(url, children, marked)
    }

    /// Resolve a link destination against the note's object URI and keep only validated
    /// absolute `http(s)` destinations. Anything else renders its children as text.
    fn link(&self, node: NodeRef<'_, Node>) -> Option<url::Url> {
        let element = node.value().as_element()?;
        let href = element.attr("href")?;
        if href.trim().is_empty() || href.len() > MAX_LINK_BYTES {
            return None;
        }
        let url = self.base?.join(href).ok()?;
        nyatilake_mfm::is_safe_url(url.as_str()).then_some(url)
    }

    /// `Some(Emoji)` for an image of a verified remote emoji tag, `Some(Text)` for an
    /// emoji image whose name is not verified (the plain short code survives), `None`
    /// for any other image, which is ignored.
    fn emoji(&self, node: NodeRef<'_, Node>) -> Option<HtmlInline> {
        let element = node.value().as_element()?;
        let is_emoji = element.attr("class").is_some_and(|classes| {
            classes
                .split_whitespace()
                .any(|class| class == "emoji" || class.ends_with("-emoji"))
        });
        if !is_emoji {
            return None;
        }
        let alt = element.attr("alt").unwrap_or_default().trim();
        let alt = alt.strip_prefix('[').unwrap_or(alt);
        let alt = alt.strip_suffix(']').unwrap_or(alt);
        let name = local_emoji_name(alt).or_else(|| is_emoji_name(alt).then_some(alt))?;
        if (self.verified)(name) {
            Some(HtmlInline::Emoji {
                name: name.to_owned(),
            })
        } else {
            Some(HtmlInline::Text(format!(":{name}:")))
        }
    }
}

#[cfg(feature = "server")]
fn wrap_paragraph(children: Vec<HtmlInline>) -> Vec<HtmlBlock> {
    if children.is_empty() {
        Vec::new()
    } else {
        vec![HtmlBlock::Paragraph { children }]
    }
}

/// A block container seen in inline position flattens to literal text; code keeps its
/// code semantics.
#[cfg(feature = "server")]
fn block_into_inline(block: HtmlBlock) -> HtmlInline {
    match block {
        HtmlBlock::Code { text } => HtmlInline::Code(text),
        block => {
            let mut value = String::new();
            collect_text(std::slice::from_ref(&block), &mut value);
            HtmlInline::Text(value)
        }
    }
}

#[cfg(feature = "server")]
fn collect_text(blocks: &[HtmlBlock], output: &mut String) {
    for block in blocks {
        match block {
            HtmlBlock::Paragraph { children } => collect_inline_text(children, output),
            HtmlBlock::Quote { children } => {
                output.push('\n');
                collect_text(children, output);
            }
            HtmlBlock::List { items, .. } => {
                for item in items {
                    output.push('\n');
                    collect_text(item, output);
                }
            }
            HtmlBlock::Code { text } => {
                output.push('\n');
                output.push_str(text);
            }
            HtmlBlock::Source { url } => {
                output.push('\n');
                output.push_str(url);
            }
        }
    }
}

#[cfg(feature = "server")]
fn collect_inline_text(children: &[HtmlInline], output: &mut String) {
    for child in children {
        match child {
            HtmlInline::Text(value) | HtmlInline::Verbatim(value) | HtmlInline::Code(value) => {
                output.push_str(value)
            }
            HtmlInline::Break => output.push('\n'),
            HtmlInline::Emoji { name } => {
                output.push(':');
                output.push_str(name);
                output.push(':');
            }
            HtmlInline::Bold(children)
            | HtmlInline::Italic(children)
            | HtmlInline::Strike(children)
            | HtmlInline::Link { children, .. }
            | HtmlInline::Mention { children, .. } => collect_inline_text(children, output),
        }
    }
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;

    fn base() -> url::Url {
        url::Url::parse("https://remote.example/notes/1").unwrap()
    }

    fn parse(html: &str) -> Option<HtmlBody> {
        HtmlBody::parse(html, &base(), |name| name == "cat", &MentionTags::default())
    }

    fn parse_with(html: &str, tags: &str) -> Option<HtmlBody> {
        let value: serde_json::Value = serde_json::from_str(tags).unwrap();
        let mentions = MentionTags::bind(
            &MentionTags::declared(&value),
            &std::collections::BTreeMap::new(),
            Some("remote.example"),
            "lake.test",
        );
        HtmlBody::parse(html, &base(), |name| name == "cat", &mentions)
    }

    #[test]
    fn projects_the_permitted_document_structure() {
        let body = parse(
            "<p>hi <b>bold</b><br><i>it</i> <del>gone</del> <code>:cat: https://x.test</code></p>\
             <ul><li><p>one</p></li><li>two</li></ul>\
             <blockquote>quoted</blockquote>\
             <pre>a<b>c</b>d</pre>",
        )
        .expect("projection");
        assert_eq!(
            body.blocks,
            vec![
                HtmlBlock::Paragraph {
                    children: vec![
                        HtmlInline::Text("hi ".into()),
                        HtmlInline::Bold(vec![HtmlInline::Text("bold".into())]),
                        HtmlInline::Break,
                        HtmlInline::Italic(vec![HtmlInline::Text("it".into())]),
                        HtmlInline::Text(" ".into()),
                        HtmlInline::Strike(vec![HtmlInline::Text("gone".into())]),
                        HtmlInline::Text(" ".into()),
                        HtmlInline::Code(":cat: https://x.test".into()),
                    ],
                },
                HtmlBlock::List {
                    ordered: false,
                    items: vec![
                        vec![HtmlBlock::Paragraph {
                            children: vec![HtmlInline::Text("one".into())],
                        }],
                        vec![HtmlBlock::Paragraph {
                            children: vec![HtmlInline::Text("two".into())],
                        }],
                    ],
                },
                HtmlBlock::Quote {
                    children: vec![HtmlBlock::Paragraph {
                        children: vec![HtmlInline::Text("quoted".into())],
                    }],
                },
                HtmlBlock::Code { text: "acd".into() },
            ],
        );
    }

    #[test]
    fn keeps_root_emphasis_and_ignores_empty_headings() {
        let body = parse("<strong>top</strong><h2></h2><p>after</p>").expect("projection");
        assert_eq!(
            body.blocks,
            vec![
                HtmlBlock::Paragraph {
                    children: vec![HtmlInline::Bold(vec![HtmlInline::Text("top".into())])],
                },
                HtmlBlock::Paragraph {
                    children: vec![HtmlInline::Text("after".into())],
                },
            ],
        );
    }

    #[test]
    fn keeps_fragment_links_inline_with_the_source_line_breaks() {
        const URL: &str = "https://example.invalid/a";
        let link = HtmlInline::Link {
            url: URL.into(),
            children: vec![HtmlInline::Text(URL.into())],
        };
        for (prefix, breaks, suffix) in [
            ("", 0, " 다음 문단"),
            ("", 1, "다음 문단"),
            ("", 2, "다음 문단"),
            ("", 3, "다음 문단"),
            ("앞 문장 ", 0, " 뒷 문장"),
            ("앞 문장 ", 2, "다음 문단"),
            ("앞 문장 ", 0, ""),
        ] {
            let source = format!("{prefix}{URL}{}{suffix}", "\n".repeat(breaks));
            let html = nyatilake_mfm::to_html(&nyatilake_mfm::parse(&source));
            let body = parse(&html).expect("projected MFM HTML fragment");
            let mut children = Vec::new();
            if !prefix.is_empty() {
                children.push(HtmlInline::Text(prefix.into()));
            }
            children.push(link.clone());
            children.extend(std::iter::repeat_n(HtmlInline::Break, breaks));
            if !suffix.is_empty() {
                children.push(HtmlInline::Text(suffix.into()));
            }
            assert_eq!(
                body.blocks,
                [HtmlBlock::Paragraph { children }],
                "{source:?}"
            );
        }
    }

    #[test]
    fn keeps_only_validated_http_destinations_as_links() {
        let body = parse(
            "<p><a href=\"https://ok.test/p\">ok</a>\
             <a href=\"javascript:alert(1)\">js</a>\
             <a href=\"data:text/html,x\">data</a>\
             <a href=\"/relative\">rel</a>\
             <a href=\"//other.test/x\">proto</a>\
             <a href=\"mailto:a@b.test\">mail</a>\
             <a href=\"https://user:pw@host.test/\">creds</a></p>",
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        let links = children
            .iter()
            .filter_map(|child| match child {
                HtmlInline::Link { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            links,
            vec![
                "https://ok.test/p",
                "https://remote.example/relative",
                "https://other.test/x",
            ]
        );
        // Rejected anchors keep their children as text.
        let text = children
            .iter()
            .filter_map(|child| match child {
                HtmlInline::Text(value) => Some(value.as_str()),
                _ => None,
            })
            .collect::<String>();
        for word in ["js", "data", "mail", "creds"] {
            assert!(text.contains(word), "{word} lost");
        }
        assert_eq!(
            body.link_urls(),
            vec![
                "https://ok.test/p",
                "https://remote.example/relative",
                "https://other.test/x",
            ]
        );
    }

    #[test]
    fn misskey_literal_shortcodes_in_html_become_verified_emoji_only() {
        // Misskey serializes MFM custom emoji as `\u200b:name:\u200b` text inside
        // `content`; the note's `tag` entries are the only authority for the icon.
        let html = "<p>\u{200b}:cat:\u{200b}\u{200b}:cat:\u{200b} :dog: <code>:cat:</code></p>";
        let body = parse(html).expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(
            children,
            &vec![
                HtmlInline::Text("\u{200b}".into()),
                HtmlInline::Emoji { name: "cat".into() },
                HtmlInline::Text("\u{200b}\u{200b}".into()),
                HtmlInline::Emoji { name: "cat".into() },
                HtmlInline::Text("\u{200b} :dog: ".into()),
                HtmlInline::Code(":cat:".into()),
            ],
        );
    }

    #[test]
    fn unverified_shortcodes_keep_their_whole_token() {
        // The shared grammar consumes a syntactically valid token whole, so an
        // unverified `:unknown:` never lends its closing colon to `:cat:`.
        let body = parse("<p>:unknown:cat: :cat:dog: :cat:</p>").expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(
            children,
            &vec![
                HtmlInline::Text(":unknown:cat: ".into()),
                HtmlInline::Emoji { name: "cat".into() },
                HtmlInline::Text("dog: ".into()),
                HtmlInline::Emoji { name: "cat".into() },
            ],
        );
    }

    #[test]
    fn drops_active_content_and_non_emoji_images_and_trusts_only_verified_emoji() {
        let body = parse(
            "<p>keep<script>var a=1;</script><style>p{}</style>\
             <iframe src=\"https://evil.test\"></iframe>\
             <img src=\"https://cdn.test/photo.jpg\" onerror=\"alert(1)\">\
             <img class=\"custom-emoji\" alt=\":cat:\" src=\"https://cdn.test/cat.png\">\
             <img class=\"emoji\" alt=\":dog:\" src=\"https://cdn.test/dog.png\"></p>",
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(
            children,
            &vec![
                HtmlInline::Text("keep".into()),
                HtmlInline::Emoji { name: "cat".into() },
                HtmlInline::Text(":dog:".into()),
            ],
        );
    }

    #[test]
    fn unprojectable_documents_keep_the_plain_rendering() {
        assert!(parse("").is_none());
        assert!(parse("<script>1</script><style>p{}</style>").is_none());
        assert!(parse(&"<div>".repeat(128)).is_none(), "depth budget");
        assert!(
            parse(&vec!["<p>x</p>"; 4_000].join("")).is_none(),
            "node budget"
        );
    }

    #[test]
    fn long_and_blank_href_destinations_are_not_links() {
        let long = format!("https://ok.test/{}", "x".repeat(2_100));
        let body = parse(&format!(
            "<p><a href=\"{long}\">far</a><a href=\" \">blank</a></p>"
        ))
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert!(children
            .iter()
            .all(|child| !matches!(child, HtmlInline::Link { .. })));
    }

    #[test]
    fn declared_mention_anchors_become_mentions_and_ordinary_links_stay_links() {
        let body = parse_with(
            "<p><span class=\"h-card\"><a href=\"https://other.test/@cat\" class=\"u-url mention\">@<span>cat</span></a></span> \
             <a href=\"https://plain.test/post\">@cat</a></p>",
            r#"[{"type":"Mention","href":"https://other.test/@cat","name":"@cat@other.test"}]"#,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        // The tagged anchor is a mention even though its href is an opaque web URL;
        // the identically-labelled untagged anchor stays an ordinary external link.
        assert!(children.iter().any(|child| matches!(
            child,
            HtmlInline::Mention { acct: Some(acct), external_url: Some(url), .. }
                if acct == "cat@other.test" && url == "https://other.test/@cat"
        )));
        assert!(children.iter().any(|child| matches!(
            child,
            HtmlInline::Link { url, .. } if url == "https://plain.test/post"
        )));
        assert_eq!(body.link_urls(), vec!["https://plain.test/post"]);
    }

    #[test]
    fn gts_hcard_bare_label_binds_the_declared_qualified_mention() {
        // Real shape from https://bakedbean.xyz/@makatofu/117714137105938154: the
        // anchor is the mentioned account's profile page, the label is a bare
        // `@user`, and the declared tag href is the actor's canonical AP id.
        let body = parse_with(
            "<p><span class=\"h-card\" translate=\"no\"><a href=\"https://my.nekopara.love/@Grinoy_d\" class=\"u-url mention\">@<span>Grinoy_d</span></a></span> 사회주의자 키타 이쿠요</p>",
            r#"[{"type":"Mention","href":"https://my.nekopara.love/ap/users/117185568403397123","name":"@Grinoy_d@my.nekopara.love"}]"#,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(
            children[0],
            HtmlInline::Mention {
                acct: Some("grinoy_d@my.nekopara.love".into()),
                external_url: Some("https://my.nekopara.love/@Grinoy_d".into()),
                children: vec![
                    HtmlInline::Text("@".into()),
                    HtmlInline::Text("Grinoy_d".into()),
                ],
            }
        );
        assert_eq!(body.link_urls(), Vec::<String>::new());

        // Two distinct accounts share the bare name `@A`; only the declaration whose
        // host is the anchor's own authority may bind.
        let body = parse_with(
            "<p><a class=\"u-url mention\" href=\"https://peer.example/@A\">@A</a></p>",
            r#"[{"type":"Mention","href":"https://author.example/ap/users/1","name":"@A@author.example"},
                {"type":"Mention","href":"https://peer.example/ap/users/2","name":"@A@peer.example"}]"#,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(
            children[0],
            HtmlInline::Mention {
                acct: Some("a@peer.example".into()),
                external_url: Some("https://peer.example/@A".into()),
                children: vec![HtmlInline::Text("@A".into())],
            }
        );

        // The same bare label on a different host than the declared account's own
        // host does not bind: the anchor only cross-checks, it never invents identity.
        let body = parse_with(
            "<p><a class=\"u-url mention\" href=\"https://other.example/@Grinoy_d\">@Grinoy_d</a></p>",
            r#"[{"type":"Mention","href":"https://my.nekopara.love/ap/users/117185568403397123","name":"@Grinoy_d@my.nekopara.love"}]"#,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        assert!(matches!(&children[0], HtmlInline::Link { url, .. }
            if url == "https://other.example/@Grinoy_d"));
    }

    #[test]
    fn misskey_profile_anchors_bind_without_mistaking_an_ordinary_link_for_a_mention() {
        let body = parse_with(
            r#"<p><a class="u-url mention" href="/@cat">@cat</a>
               <a class="mention" href="https://lake.test/@local">@local@lake.test</a>
               <a class="mention" href="https://unrelated.test/path">@other</a></p>"#,
            r#"[{"type":"Mention","href":"https://remote.example/users/opaque-id","name":"@cat"}]"#,
        )
        .unwrap();
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph")
        };
        let handles: Vec<_> = children
            .iter()
            .filter_map(|node| match node {
                HtmlInline::Mention {
                    acct: Some(acct),
                    external_url,
                    ..
                } => Some((acct.as_str(), external_url.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(
            handles,
            [
                ("cat@remote.example", Some("https://remote.example/@cat")),
                ("local", None),
            ]
        );
        assert_eq!(body.link_urls(), ["https://unrelated.test/path"]);
    }

    #[test]
    fn mention_accounts_come_from_the_declaration_not_the_href_path() {
        let tags = r#"[
            {"type":"Mention","href":"https://remote.example/users/9a4f","name":"@Friend@LAKE.TEST"},
            {"type":"Mention","href":"https://remote.example/notes/users/9b7c","name":"@nobody"},
            {"type":"Mention","href":"https://remote.example/users/9d1e","name":"@broken!!"},
            {"type":"Mention","href":"https://remote.example/users/9f2a"}
        ]"#;
        // The second anchor is a genuine relative href against the note's own
        // directory, like an emitter's sibling path; the others address the host root.
        let body = parse_with(
            "<p><a href=\"/users/9a4f\">@Friend</a> <a href=\"users/9b7c\">@nobody</a> \
             <a href=\"https://remote.example/users/9d1e\">@broken!!</a> \
             <a href=\"https://remote.example/users/9f2a\">@gone</a> \
             <a href=\"https://remote.example/users/9999\">@elsewhere</a></p>",
            tags,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };
        let mut mention_accts = children.iter().filter_map(|child| match child {
            HtmlInline::Mention { acct, .. } => Some(acct.clone()),
            _ => None,
        });

        // Qualified with our own host: routed as a local account.
        assert_eq!(mention_accts.next(), Some(Some("friend".into())));

        // Unqualified: relative to the author's origin.
        assert_eq!(
            mention_accts.next(),
            Some(Some("nobody@remote.example".into()))
        );

        // Malformed and absent names stay non-links.
        assert_eq!(mention_accts.next(), Some(None));
        assert_eq!(mention_accts.next(), Some(None));
        assert_eq!(mention_accts.next(), None);

        assert!(children.iter().any(|child| matches!(
            child,
            HtmlInline::Link { url, .. } if url == "https://remote.example/users/9999"
        )));
    }

    #[test]
    fn known_accounts_route_nameless_tags_and_outrank_declarations() {
        let mut known: std::collections::BTreeMap<String, Option<String>> =
            std::collections::BTreeMap::new();
        known.insert(
            "https://remote.example/ap/actors/frog".into(),
            Some("frog".into()),
        );
        known.insert("https://remote.example/claims/one".into(), None);

        let tags = serde_json::json!([
            {"type":"Mention","href":"https://remote.example/ap/actors/frog","name":"@Wrong@wrong.test"},
            {"type":"Mention","href":"https://remote.example/claims/one","name":"@whoever@other.test"},
            {"type":"Mention","href":"https://remote.example/unknown","name":"@guest@other.test"},
            {"type":"Mention","href":"https://remote.example/anonymous"}
        ]);
        let mentions = MentionTags::bind(
            &MentionTags::declared(&tags),
            &known,
            Some("remote.example"),
            "lake.test",
        );

        let body = HtmlBody::parse(
            "<p><a href=\"/ap/actors/frog\">@Frog</a> <a href=\"/claims/one\">@whoever</a> \
             <a href=\"https://remote.example/unknown\">@guest</a> \
             <a href=\"https://remote.example/anonymous\">@anon</a></p>",
            &base(),
            |_| false,
            &mentions,
        )
        .expect("projection");
        let HtmlBlock::Paragraph { children } = &body.blocks[0] else {
            panic!("paragraph");
        };

        let accts = children
            .iter()
            .filter_map(|child| match child {
                HtmlInline::Mention {
                    acct, external_url, ..
                } => Some((acct.as_deref(), external_url.as_deref())),
                _ => None,
            })
            .collect::<Vec<_>>();

        // Known binding outranks an inconsistent name; an ambiguous href fails
        // closed even with a name; an unknown tag routes by name; an unknown
        // nameless tag stays a label.
        assert_eq!(
            accts,
            vec![
                (Some("frog"), None),
                (None, None),
                (Some("guest@other.test"), None),
                (None, None),
            ]
        );
    }

    #[test]
    fn mention_acct_normalizes_declared_names() {
        let author = Some("remote.example");
        assert_eq!(
            mention_acct("@User", author, "lake.test").as_deref(),
            Some("user@remote.example")
        );
        assert_eq!(
            mention_acct("@User", None, "lake.test").as_deref(),
            Some("user")
        );

        // Our own host is complete too: never re-qualified by the author.
        assert_eq!(
            mention_acct("@User@LAKE.TEST", author, "lake.test").as_deref(),
            Some("user")
        );
        assert_eq!(
            mention_acct("@Cat@remote.example:8481", author, "lake.test").as_deref(),
            Some("cat@remote.example:8481")
        );

        // Remote hosts, with ports, route as declared.
        assert_eq!(
            mention_acct("@Cat@art.example:8481", author, "lake.test").as_deref(),
            Some("cat@art.example:8481")
        );
        assert_eq!(
            mention_acct("@user@host", author, "lake.test").as_deref(),
            Some("user@host"),
            "dot-less host still routes"
        );
        assert_eq!(
            mention_acct("@user@lake.test", Some("lake.test"), "lake.test").as_deref(),
            Some("user")
        );

        // Malformed declarations stay plain labels.
        assert_eq!(mention_acct("user", author, "lake.test"), None, "missing @");
        assert_eq!(
            mention_acct("@user@", author, "lake.test"),
            None,
            "trailing @"
        );
        assert_eq!(
            mention_acct("@a@b@c.test", author, "lake.test"),
            None,
            "double host"
        );
        assert_eq!(mention_acct("@us er", author, "lake.test"), None, "space");
        assert_eq!(mention_acct("@", author, "lake.test"), None, "bare @");
    }
}
