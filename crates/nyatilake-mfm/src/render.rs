use crate::{parse, Document, Node};
use unicode_properties::{EmojiStatus, UnicodeEmoji};
use unicode_segmentation::UnicodeSegmentation;

pub fn is_display_emoji(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    if !first.is_emoji_char()
        || text.contains('\u{fe0e}')
        || text.graphemes(true).next() != Some(text)
    {
        return false;
    }
    if first.is_ascii() {
        return text.ends_with('\u{20e3}');
    }
    text.contains('\u{fe0f}')
        || match first.emoji_status() {
            EmojiStatus::EmojiPresentation
            | EmojiStatus::EmojiPresentationAndModifierBase
            | EmojiStatus::EmojiPresentationAndEmojiComponent
            | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent => true,
            EmojiStatus::EmojiModifierBase => text.chars().nth(1).is_some_and(|modifier| {
                modifier.emoji_status()
                    == EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
            }),
            _ => false,
        }
}

pub fn is_safe_url(value: &str) -> bool {
    if value.chars().any(|c| c.is_control() || c.is_whitespace()) || value.contains('\\') {
        return false;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub fn plain_text(source: &str) -> String {
    to_plain_text(&parse(source))
}

pub fn to_plain_text(document: &Document) -> String {
    let mut output = String::new();
    visit_text(document, |part| match part {
        TextPart::Text(text) => output.push_str(text),
        TextPart::CustomEmoji(name) => {
            output.push(':');
            output.push_str(name);
            output.push(':');
        }
    });
    output
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPart<'a> {
    Text(&'a str),
    CustomEmoji(&'a str),
}

pub fn visit_text<'a>(document: &'a Document, mut visit: impl FnMut(TextPart<'a>)) {
    text_nodes(&document.nodes, &mut visit);
}

pub fn custom_emoji_names(document: &Document) -> std::collections::BTreeSet<&str> {
    let mut names = std::collections::BTreeSet::new();
    visit_text(document, |part| {
        if let TextPart::CustomEmoji(name) = part {
            names.insert(name);
        }
    });
    names
}

fn text_nodes<'a>(nodes: &'a [Node], visit: &mut impl FnMut(TextPart<'a>)) {
    for node in nodes {
        match node {
            Node::Text(text)
            | Node::Plain(text)
            | Node::InlineCode(text)
            | Node::UnicodeEmoji(text)
            | Node::Url(text)
            | Node::Mention(text) => visit(TextPart::Text(text)),
            Node::Newline => visit(TextPart::Text("\n")),
            Node::CustomEmoji(name) => visit(TextPart::CustomEmoji(name)),
            Node::Hashtag(tag) => {
                visit(TextPart::Text("#"));
                visit(TextPart::Text(tag));
            }
            Node::CodeBlock { code, .. } => visit(TextPart::Text(code)),
            Node::Bold(children)
            | Node::Italic(children)
            | Node::Strike(children)
            | Node::Small(children)
            | Node::Quote(children)
            | Node::Center(children)
            | Node::Link { children, .. }
            | Node::Function { children, .. } => text_nodes(children, visit),
        }
    }
}

/// Nodes for HTML line layout. The AST retains the original line breaks for text
/// consumers; a block already ends its own line, so don't end it again with a br.
pub fn layout_nodes(nodes: &[Node], quoted: bool) -> impl Iterator<Item = &Node> {
    let trailing_quote_row = quoted && matches!(nodes.last(), None | Some(Node::Newline));
    nodes
        .iter()
        .enumerate()
        .filter_map(move |(index, node)| {
            if matches!(node, Node::Newline)
                && index > 0
                && matches!(
                    nodes[index - 1],
                    Node::Quote(_) | Node::Center(_) | Node::CodeBlock { .. }
                )
            {
                None
            } else {
                Some(node)
            }
        })
        .chain(trailing_quote_row.then_some(&Node::Newline))
}

/// Portable HTML for future external/federated views. This escapes all user
/// strings and only emits fixed tags and HTTP(S) links. It has no raw-HTML path,
/// remote emoji URLs, inline CSS, scripts or assumptions about local routes.
/// Decorative effects become their readable content in this portable output.
pub fn to_html(document: &Document) -> String {
    let mut output = String::new();
    html_nodes(&document.nodes, &mut output, false);
    output
}

fn html_nodes(nodes: &[Node], output: &mut String, quoted: bool) {
    for node in layout_nodes(nodes, quoted) {
        match node {
            Node::Text(text)
            | Node::Plain(text)
            | Node::UnicodeEmoji(text)
            | Node::Mention(text) => escape_text(text, output),
            Node::Newline => output.push_str("<br>"),

            Node::CustomEmoji(name) => {
                output.push(':');
                escape(name, output);
                output.push(':');
            }
            Node::Hashtag(tag) => {
                output.push('#');
                escape(tag, output);
            }

            Node::InlineCode(code) => wrap_text("code", code, output),
            Node::CodeBlock { code, .. } => {
                output.push_str("<pre>");
                wrap_text("code", code, output);
                output.push_str("</pre>");
            }

            Node::Bold(children) => wrap("strong", children, output),
            Node::Italic(children) => wrap("em", children, output),
            Node::Strike(children) => wrap("del", children, output),
            Node::Small(children) => wrap("small", children, output),
            Node::Quote(children) => wrap("blockquote", children, output),
            Node::Center(children) => wrap("div", children, output),
            Node::Function { children, .. } => html_nodes(children, output, false),

            Node::Url(url) => {
                if is_safe_url(url) {
                    link_open(url, output);
                    escape(url, output);
                    output.push_str("</a>");
                } else {
                    escape(url, output);
                }
            }
            Node::Link { url, children, .. } => {
                if is_safe_url(url) {
                    link_open(url, output);
                    html_nodes(children, output, false);
                    output.push_str("</a>");
                } else {
                    html_nodes(children, output, false);
                }
            }
        }
    }
}

fn wrap(tag: &str, children: &[Node], output: &mut String) {
    output.push('<');
    output.push_str(tag);
    output.push('>');
    html_nodes(children, output, tag == "blockquote");
    output.push_str("</");
    output.push_str(tag);
    output.push('>');
}

fn wrap_text(tag: &str, text: &str, output: &mut String) {
    output.push('<');
    output.push_str(tag);
    output.push('>');
    escape(text, output);
    output.push_str("</");
    output.push_str(tag);
    output.push('>');
}

fn link_open(url: &str, output: &mut String) {
    output.push_str("<a href=\"");
    escape(url, output);
    output.push_str("\" rel=\"nofollow noopener noreferrer\">");
}

fn escape(text: &str, output: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            _ => output.push(ch),
        }
    }
}

fn escape_text(text: &str, output: &mut String) {
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if matches!(bytes[index], b'\n' | b'\r') {
            escape(&text[start..index], output);
            output.push_str("<br>");
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
            }
            start = index + 1;
        }
        index += 1;
    }
    escape(&text[start..], output);
}
