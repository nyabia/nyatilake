//! Typed projection of remote HTML note bodies.
//!
//! Remote notes keep their original ActivityPub `content` HTML. Display does not run that
//! HTML through MFM and never injects it raw: the server parses it once with the html5ever
//! tree parser and projects the permitted subset onto the nodes below. Dioxus escapes text
//! and attribute values when the UI renders them, and only validated absolute `http(s)`
//! destinations survive as links. Active content, styling and non-emoji images are dropped.
//! Parsing is bounded by size, depth and node budgets; a note that exceeds a budget keeps
//! the existing plain-text rendering instead of a typed body.

use serde::{Deserialize, Serialize};

/// Largest HTML body accepted for projection. Receive enforces the same bound at ingest;
/// hydration re-checks because it parses retained rows.
#[cfg(feature = "server")]
const MAX_HTML_BYTES: usize = 100_000;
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
            Self::Bold(children) | Self::Italic(children) | Self::Strike(children) => children,
            Self::Text(_) | Self::Break | Self::Code(_) | Self::Emoji { .. } => return,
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
    /// tag for that name was validated against the note author. `None` means: keep the
    /// existing plain-text rendering.
    pub fn parse(html: &str, base: &url::Url, verified: impl Fn(&str) -> bool) -> Option<Self> {
        if html.is_empty() || html.len() > MAX_HTML_BYTES {
            return None;
        }
        let document = scraper::Html::parse_fragment(html);
        let mut parser = Projector {
            base,
            verified: &verified,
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
    base: &'a url::Url,
    verified: &'a dyn Fn(&str) -> bool,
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
                Node::Element(_) => queue.extend(child.children().rev()),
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
                    self.spend(1)?;
                    inline.push(HtmlInline::Text(value.to_string()));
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
                "a" => match self.link(child) {
                    Some(url) => {
                        let children = self.inlines(child.children(), depth + 1)?;
                        self.spend(1)?;
                        vec![HtmlBlock::Paragraph {
                            children: vec![HtmlInline::Link { url, children }],
                        }]
                    }
                    None => {
                        inline.extend(self.inlines(child.children(), depth + 1)?);
                        Vec::new()
                    }
                },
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
                Node::Text(value) => {
                    self.spend(1)?;
                    output.push(HtmlInline::Text(value.to_string()));
                }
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
                Some(url) => Some(HtmlInline::Link {
                    url,
                    children: self.inlines(child.children(), depth + 1)?,
                }),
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

    /// Resolve a link destination against the note's object URI and keep only validated
    /// absolute `http(s)` destinations. Anything else renders its children as text.
    fn link(&self, node: NodeRef<'_, Node>) -> Option<String> {
        let element = node.value().as_element()?;
        let href = element.attr("href")?;
        if href.trim().is_empty() || href.len() > MAX_LINK_BYTES {
            return None;
        }
        let url: String = self.base.join(href).ok()?.into();
        nyatilake_mfm::is_safe_url(&url).then_some(url)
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
        let name = crate::models::local_emoji_name(alt)
            .or_else(|| crate::models::is_emoji_name(alt).then_some(alt))?;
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
    (!children.is_empty())
        .then(|| vec![HtmlBlock::Paragraph { children }])
        .unwrap_or_default()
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
            HtmlInline::Text(value) | HtmlInline::Code(value) => output.push_str(value),
            HtmlInline::Break => output.push('\n'),
            HtmlInline::Emoji { name } => {
                output.push(':');
                output.push_str(name);
                output.push(':');
            }
            HtmlInline::Bold(children)
            | HtmlInline::Italic(children)
            | HtmlInline::Strike(children)
            | HtmlInline::Link { children, .. } => collect_inline_text(children, output),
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
        HtmlBody::parse(html, &base(), |name| name == "cat")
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
}
