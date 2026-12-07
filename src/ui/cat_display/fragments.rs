use crate::models::{
    emoji::EmojiOccurrence,
    note_html::{HtmlBlock, HtmlBody, HtmlInline},
};
use nyatilake_mfm::{Document, Node};
use unicode_segmentation::UnicodeSegmentation;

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
            HtmlBlock::List { items, .. } => {
                items.iter_mut().for_each(|item| blocks(item, replace))
            }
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
            Node::Bold(children)
            | Node::Italic(children)
            | Node::Strike(children)
            | Node::Small(children)
            | Node::Quote(children)
            | Node::Center(children)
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

fn excerpt(
    text: &mut String,
    emojis: &mut Vec<EmojiOccurrence>,
    replace: &mut impl FnMut(&str) -> Option<String>,
) {
    let mut output = None;
    let mut written = 0;
    let mut cursor = 0;
    emojis.retain_mut(|emoji| {
        let token = emoji.token();
        if emoji.start < cursor
            || !text
                .get(emoji.start..)
                .is_some_and(|s| s.starts_with(&token))
        {
            return false;
        }

        rewrite_range(
            text,
            cursor,
            emoji.start,
            &mut output,
            &mut written,
            replace,
        );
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

// Conservative scanner for flattened excerpts and source snapshots. A prefix
// may end in the middle of a protected token; never send that tail to a guest.
fn balanced_prefix(text: &str, open: u8, close: u8) -> usize {
    let mut depth = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == open {
            depth += 1;
        } else if byte == close {
            depth -= 1;
            if depth == 0 {
                return index + 1;
            }
        }
    }
    text.len()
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
    let mut offer = |from, to| {
        let Some(input) = source.get(from..to).filter(|s| !s.trim().is_empty()) else {
            return;
        };
        if let Some(next) = replace(input).filter(|next| next != input) {
            let out = output.get_or_insert_with(|| String::with_capacity(source.len()));
            out.push_str(&source[*written..from]);
            out.push_str(&next);
            *written = to;
        }
    };
    let mut write = |from: usize, to: usize| {
        let mut start = from;
        let text = &source[from..to];
        if !text.is_ascii() {
            for (index, glyph) in text.grapheme_indices(true) {
                if nyatilake_mfm::is_display_emoji(glyph) {
                    offer(start, from + index);
                    start = from + index + glyph.len();
                }
            }
        }
        offer(start, to);
    };
    while at < end {
        let rest = &source[at..end];
        let c = rest.chars().next().expect("nonempty text suffix");
        let protected = if c == '`' {
            let n = rest.bytes().take_while(|&b| b == b'`').count();
            Some(rest[n..].find(&rest[..n]).map_or(rest.len(), |i| n + i + n))
        } else if rest.starts_with("$[") {
            Some(1 + balanced_prefix(&rest[1..], b'[', b']'))
        } else if c == '[' {
            let label = balanced_prefix(rest, b'[', b']');
            let tail = &rest[label..];
            Some(
                label
                    + if tail.starts_with('(') {
                        balanced_prefix(tail, b'(', b')')
                    } else {
                        0
                    },
            )
        } else if let Some(inner) = rest.strip_prefix("<plain>") {
            Some(inner.find("</plain>").map_or(rest.len(), |i| i + 15))
        } else if rest.starts_with("https://") || rest.starts_with("http://") {
            Some(rest.find(char::is_whitespace).unwrap_or(rest.len()))
        } else if c == ':' {
            let name = rest[1..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || b"_+-".contains(b))
                .count();
            (name > 0 && (rest.as_bytes().get(name + 1) == Some(&b':') || name + 1 == rest.len()))
                .then_some((name + 2).min(rest.len()))
        } else {
            None
        }
        .or_else(|| {
            if !word_start || c.is_whitespace() {
                return None;
            }
            let word = rest.split_whitespace().next().expect("nonempty word");
            (word.contains(['@', '#'])
                || word.contains("://")
                || word.contains("](")
                || (word.starts_with(':') && word[1..].contains(':')))
            .then_some(word.len())
        });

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
            HtmlInline::Verbatim("MFM plain".into()),
        ];
        let mut children = vec![HtmlInline::Text("visible".into())];
        children.extend(protected.clone());
        let mut html = Some(HtmlBody {
            blocks: vec![HtmlBlock::Paragraph { children }],
        });
        rewrite(
            &mut String::new(),
            &mut html,
            &mut None,
            &mut Vec::new(),
            |input| {
                assert_eq!(input, "visible");
                Some("changed".into())
            },
        );

        let mut expected = vec![HtmlInline::Text("changed".into())];
        expected.extend(protected);
        assert_eq!(
            html.unwrap().blocks,
            [HtmlBlock::Paragraph { children: expected }]
        );
    }

    #[test]
    fn display_only_sends_text_and_never_reparses_guest_output() {
        let mut doc = Some(nyatilake_mfm::parse(
            "hello **there** @author https://example.org `code` :blob:",
        ));
        let mut seen = Vec::new();
        rewrite(
            &mut String::new(),
            &mut None,
            &mut doc,
            &mut Vec::new(),
            |text| {
                seen.push(text.trim().to_owned());
                Some("@other".into())
            },
        );
        let doc = doc.unwrap();
        assert_eq!(seen, ["hello", "there"]);
        assert!(doc.nodes.contains(&Node::Mention("@author".into())));
        assert!(!doc.nodes.contains(&Node::Mention("@other".into())));
    }

    #[test]
    fn excerpt_preserves_protected_tokens_and_updates_emoji_offsets() {
        let mut text = "hello @author `keep code` :blob: https://example.org world".to_string();
        let mut emojis = vec![EmojiOccurrence {
            start: text.find(":blob:").unwrap(),
            name: "blob".into(),
            image_alt: false,
        }];
        let mut seen = Vec::new();
        rewrite(&mut text, &mut None, &mut None, &mut emojis, |input| {
            seen.push(input.trim().to_owned());
            Some(
                input
                    .replace("hello", "greetings")
                    .replace("world", "earth"),
            )
        });
        assert_eq!(seen, ["hello", "world"]);
        assert_eq!(
            text,
            "greetings @author `keep code` :blob: https://example.org earth"
        );
        assert_eq!(emojis[0].start, text.find(":blob:").unwrap());
    }

    #[test]
    fn source_snapshots_keep_link_labels_nested_controls_and_graphemes_out_of_guest() {
        let mut source =
            "start [two words](https://test/nana) $[x $[y a] b] 👩🏽‍💻 :banana: end".to_owned();
        rewrite(&mut source, &mut None, &mut None, &mut vec![], |fragment| {
            assert!(!fragment.contains("👩🏽‍💻"));
            Some(
                fragment
                    .replace("start", "first")
                    .replace("end", "last")
                    .to_ascii_uppercase(),
            )
        });
        assert_eq!(
            source,
            "FIRST [two words](https://test/nana) $[x $[y a] b] 👩🏽‍💻 :banana: LAST"
        );
    }
}
