use crate::models::{EmojiOccurrence, HtmlBlock, HtmlInline};

pub(super) fn blocks(nodes: &mut [HtmlBlock]) {
    for node in nodes {
        match node {
            HtmlBlock::Paragraph { children } => inlines(children),
            HtmlBlock::Quote { children } => blocks(children),
            HtmlBlock::List { items, .. } => items.iter_mut().for_each(|item| blocks(item)),
            HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
        }
    }
}

fn inlines(nodes: &mut [HtmlInline]) {
    for node in nodes {
        match node {
            HtmlInline::Text(text) => *text = nyatilake_iscat::text(text),
            HtmlInline::Bold(nodes) | HtmlInline::Italic(nodes) | HtmlInline::Strike(nodes) => {
                inlines(nodes)
            }
            _ => {}
        }
    }
}

pub(super) fn excerpt(source: &str, emojis: &mut Vec<EmojiOccurrence>) -> String {
    let mut out = String::with_capacity(source.len());
    let mut end = 0;
    emojis.retain_mut(|emoji| {
        let token = emoji.token();
        let Some(before) = source.get(end..emoji.start) else {
            return false;
        };
        if !source[emoji.start..].starts_with(&token) {
            return false;
        }
        out.push_str(&nyatilake_iscat::compose(before));
        end = emoji.start + token.len();
        emoji.start = out.len();
        out.push_str(&token);
        true
    });
    out.push_str(&nyatilake_iscat::compose(&source[end..]));
    out
}
