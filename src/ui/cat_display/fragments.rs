use crate::models::{EmojiOccurrence, HtmlBlock, HtmlBody, HtmlInline};
use nyatilake_mfm::{Document, Node};

pub(in crate::ui) fn rewrite(
    text: &mut String,
    html: &mut Option<HtmlBody>,
    mfm: &mut Option<Document>,
    emojis: &mut Vec<EmojiOccurrence>,
    mut replacement: impl FnMut(&str) -> Option<String>,
) {
    if let Some(body) = html {
        blocks(&mut body.blocks, &mut replacement);
    } else if let Some(doc) = mfm {
        if !doc.limited {
            nodes(&mut doc.nodes, &mut replacement);
        }
    } else {
        excerpt(text, emojis, &mut replacement);
    }
}

fn blocks(nodes: &mut [HtmlBlock], replace: &mut impl FnMut(&str) -> Option<String>) {
    for node in nodes {
        match node {
            HtmlBlock::Paragraph { children } => inlines(children, replace),
            HtmlBlock::Quote { children } => blocks(children, replace),
            HtmlBlock::List { items, .. } => items.iter_mut().for_each(|item| blocks(item, replace)),
            HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
        }
    }
}

fn inlines(nodes: &mut [HtmlInline], replace: &mut impl FnMut(&str) -> Option<String>) {
    for node in nodes {
        match node {
            HtmlInline::Text(text) => rewrite_text(text, replace),
            HtmlInline::Bold(nodes) | HtmlInline::Italic(nodes) | HtmlInline::Strike(nodes) => {
                inlines(nodes, replace);
            }
            _ => {}
        }
    }
}

fn nodes(items: &mut [Node], replace: &mut impl FnMut(&str) -> Option<String>) {
    for node in items {
        match node {
            Node::Text(text) => rewrite_text(text, replace),
            Node::Bold(children) | Node::Italic(children) | Node::Strike(children)
            | Node::Small(children) | Node::Quote(children) | Node::Center(children)
            | Node::Function { children, .. } => nodes(children, replace),
            _ => {}
        }
    }
}

fn rewrite_text(text: &mut String, replace: &mut impl FnMut(&str) -> Option<String>) {
    let mut output = None;
    let mut written = 0;
    rewrite_range(text, 0, text.len(), &mut output, &mut written, replace);
    if let Some(mut output) = output {
        output.push_str(&text[written..]);
        *text = output;
    }
}

fn excerpt(text: &mut String, emojis: &mut Vec<EmojiOccurrence>, replace: &mut impl FnMut(&str) -> Option<String>) {
    let mut output = None;
    let mut written = 0;
    let mut cursor = 0;
    emojis.retain_mut(|emoji| {
        let token = emoji.token();
        if emoji.start < cursor || !text.get(emoji.start..).is_some_and(|s| s.starts_with(&token)) {
            return false;
        }

        rewrite_range(text, cursor, emoji.start, &mut output, &mut written, replace);
        cursor = emoji.start + token.len();
        if let Some(output) = &output {
            emoji.start = output.len() + emoji.start - written;
        }
        true
    });
    rewrite_range(text, cursor, text.len(), &mut output, &mut written, replace);
    if let Some(mut output) = output {
        output.push_str(&text[written..]);
        *text = output;
    }
}

fn rewrite_range(
    source: &str,
    start: usize,
    end: usize,
    output: &mut Option<String>,
    written: &mut usize,
    replace: &mut impl FnMut(&str) -> Option<String>,
) {
    let mut plain = start;
    let mut at = start;
    let mut word_start = true;
    let mut write = |from, to| {
        let Some(input) = source.get(from..to).filter(|s| !s.trim().is_empty()) else { return };
        if let Some(next) = replace(input).filter(|next| next != input) {
            let out = output.get_or_insert_with(|| String::with_capacity(source.len()));
            out.push_str(&source[*written..from]);
            out.push_str(&next);
            *written = to;
        }
    };
    while at < end {
        let rest = &source[at..end];
        let c = rest.chars().next().expect("nonempty text suffix");
        let protected = if c == '`' {
            let n = rest.bytes().take_while(|&b| b == b'`').count();
            Some(rest[n..].find(&rest[..n]).map_or(rest.len(), |i| n + i + n))
        } else if let Some(inner) = rest.strip_prefix("$[") {
            Some(inner.find(']').map_or(rest.len(), |i| i + 3))
        } else if let Some(inner) = rest.strip_prefix("<plain>") {
            Some(inner.find("</plain>").map_or(rest.len(), |i| i + 15))
        } else if word_start && !c.is_whitespace() {
            let word = rest.split_whitespace().next().expect("nonempty word");
            (word.contains(['@', '#']) || word.contains("://") || word.contains("](")
                || (word.starts_with(':') && word[1..].contains(':')))
                .then_some(word.len())
        } else {
            None
        };

        if let Some(len) = protected {
            write(plain, at);
            at += len;
            plain = at;
            word_start = false;
        } else {
            word_start = c.is_whitespace();
            at += c.len_utf8();
        }
    }
    write(plain, end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_html_keeps_link_labels_code_and_mentions_out_of_the_guest() {
        let protected = [
            HtmlInline::Link {
                url: "https://example.org/link".into(),
                children: vec![HtmlInline::Text("link label".into())],
            },
            HtmlInline::Mention {
                acct: Some("author@example.org".into()),
                external_url: None,
                children: vec![HtmlInline::Text("@author".into())],
            },
            HtmlInline::Code("code".into()),
        ];
        let mut children = vec![HtmlInline::Text("visible".into())];
        children.extend(protected.clone());
        let mut html = Some(HtmlBody { blocks: vec![HtmlBlock::Paragraph { children }] });
        rewrite(&mut String::new(), &mut html, &mut None, &mut Vec::new(), |input| {
            assert_eq!(input, "visible");
            Some("changed".into())
        });

        let mut expected = vec![HtmlInline::Text("changed".into())];
        expected.extend(protected);
        assert_eq!(html.unwrap().blocks, [HtmlBlock::Paragraph { children: expected }]);
    }

    #[test]
    fn display_only_sends_text_and_never_reparses_guest_output() {
        let mut doc = Some(nyatilake_mfm::parse("hello **there** @author https://example.org `code` :blob:"));
        let mut seen = Vec::new();
        rewrite(&mut String::new(), &mut None, &mut doc, &mut Vec::new(), |text| {
            seen.push(text.trim().to_owned());
            Some("@other".into())
        });
        let doc = doc.unwrap();
        assert_eq!(seen, ["hello", "there"]);
        assert!(doc.nodes.contains(&Node::Mention("@author".into())));
        assert!(!doc.nodes.contains(&Node::Mention("@other".into())));
    }

    #[test]
    fn excerpt_preserves_protected_tokens_and_updates_emoji_offsets() {
        let mut text = "hello @author `keep code` :blob: https://example.org world".to_string();
        let mut emojis = vec![EmojiOccurrence { start: text.find(":blob:").unwrap(), name: "blob".into(), image_alt: false }];
        let mut seen = Vec::new();
        rewrite(&mut text, &mut None, &mut None, &mut emojis, |input| {
            seen.push(input.trim().to_owned());
            Some(input.replace("hello", "greetings").replace("world", "earth"))
        });
        assert_eq!(seen, ["hello", "world"]);
        assert_eq!(text, "greetings @author `keep code` :blob: https://example.org earth");
        assert_eq!(emojis[0].start, text.find(":blob:").unwrap());
    }
}
