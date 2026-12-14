use super::{mention_acct, HtmlBlock, HtmlBody, HtmlInline, MAX_LINK_BYTES};
use crate::models::{
    emoji::is_emoji_name,
    mentions::{mention_parts, plain_label},
};
use nyatilake_mfm::{is_safe_url, is_valid_acct, Document, Node};
use std::collections::{BTreeMap, HashSet};

// Charge inspected nodes, even when they produce nothing; count list items too.
const MAX_VISITED: usize = 128;
const MAX_DEPTH: usize = 16;
// Link targets and accounts are separate from the visible character budget.
const MAX_METADATA_BYTES: usize = 8 * 1024;

impl HtmlBody {
    /// Copy only the bounded, static prefix of an already projected remote body.
    pub fn static_excerpt(&self, limit: usize) -> Self {
        Self {
            blocks: Budget::new(limit).html_blocks(&self.blocks, 0),
        }
    }

    /// Project a parsed MFM body directly, without HTML conversion or dynamic effects.
    pub fn mfm_quote_excerpt(
        document: &Document,
        limit: usize,
        emojis: &HashSet<String>,
        author_host: Option<&str>,
        local_domain: &str,
        mention_urls: &BTreeMap<String, String>,
    ) -> Self {
        let mut blocks = Vec::new();
        MfmExcerpt {
            budget: Budget::new(limit),
            limited: document.limited,
            emojis,
            author_host,
            local_domain,
            mention_urls,
        }
        .blocks(&document.nodes, 0, &mut blocks);
        Self { blocks }
    }
}

struct Budget {
    chars: usize,
    nodes: usize,
    metadata_bytes: usize,
}

impl Budget {
    fn new(chars: usize) -> Self {
        Self {
            chars,
            nodes: MAX_VISITED,
            metadata_bytes: MAX_METADATA_BYTES,
        }
    }

    fn visit(&mut self, depth: usize) -> bool {
        if self.chars == 0 || self.nodes == 0 || depth >= MAX_DEPTH {
            return false;
        }
        self.nodes -= 1;
        true
    }

    fn text<'a>(&mut self, text: &'a str) -> &'a str {
        let mut chars = text.chars();
        self.chars -= chars.by_ref().take(self.chars).count();
        &text[..text.len() - chars.as_str().len()]
    }

    fn literal(&mut self, parts: &[&str]) -> HtmlInline {
        HtmlInline::Verbatim(parts.iter().map(|part| self.text(part)).collect())
    }

    fn emoji(&mut self, name: &str, backed: bool) -> HtmlInline {
        // The renderer can fall back to the shortcode. Budget that full label.
        if backed && is_emoji_name(name) && name.len() + 2 <= self.chars {
            self.chars -= name.len() + 2;
            HtmlInline::Emoji {
                name: name.to_owned(),
            }
        } else {
            self.literal(&[":", name, ":"])
        }
    }

    fn visible_break(&mut self) -> HtmlInline {
        self.chars -= 1;
        HtmlInline::Break
    }

    fn metadata(&mut self, value: &str) -> Option<String> {
        if value.len() > self.metadata_bytes {
            return None;
        }
        self.metadata_bytes -= value.len();
        Some(value.to_owned())
    }

    fn href(&mut self, value: &str) -> Option<String> {
        if value.len() > self.metadata_bytes || !safe_target(value) {
            return None;
        }
        self.metadata(value)
    }

    fn push_link(&mut self, output: &mut Vec<HtmlInline>, url: &str, children: Vec<HtmlInline>) {
        if children.is_empty() {
            return;
        }
        if let Some(url) = self.href(url) {
            output.push(HtmlInline::Link { url, children });
        } else {
            output.extend(children.into_iter().map(protect_label));
        }
    }

    fn push_mention(
        &mut self,
        output: &mut Vec<HtmlInline>,
        acct: Option<&str>,
        guest_url: Option<&str>,
        children: Vec<HtmlInline>,
    ) {
        if children.is_empty() {
            return;
        }
        let acct = acct.filter(|acct| is_valid_acct(acct));
        if acct.is_some_and(|acct| acct.len() > self.metadata_bytes) {
            output.extend(children.into_iter().map(protect_label));
            return;
        }

        // The typed renderer can expand a plain label with the resolved host.
        let extra = mention_expansion(acct, &children);
        if extra > self.chars {
            output.extend(children.into_iter().map(protect_label));
            return;
        }
        self.chars -= extra;
        let acct = acct.and_then(|acct| self.metadata(acct));
        let external_url = guest_url
            .filter(|_| acct.as_deref().is_some_and(|acct| acct.contains('@')))
            .and_then(|url| self.href(url));
        output.push(HtmlInline::Mention {
            acct,
            external_url,
            children,
        });
    }

    fn html_blocks(&mut self, nodes: &[HtmlBlock], depth: usize) -> Vec<HtmlBlock> {
        let mut blocks = Vec::new();
        for node in nodes {
            if !self.visit(depth) {
                break;
            }
            let block = match node {
                HtmlBlock::Paragraph { children } => {
                    let children = self.html_inlines(children, depth + 1);
                    (!children.is_empty()).then_some(HtmlBlock::Paragraph { children })
                }
                HtmlBlock::Quote { children } => {
                    let children = self.html_blocks(children, depth + 1);
                    (!children.is_empty()).then_some(HtmlBlock::Quote { children })
                }
                HtmlBlock::List { ordered, items } => self.html_list(*ordered, items, depth + 1),
                HtmlBlock::Code { text } => code_block(self.text(text)),
                HtmlBlock::Source { url } => self.source(url),
            };
            blocks.extend(block);
        }
        blocks
    }

    fn html_list(
        &mut self,
        ordered: bool,
        items: &[Vec<HtmlBlock>],
        depth: usize,
    ) -> Option<HtmlBlock> {
        let mut rows = Vec::new();
        for item in items {
            if !self.visit(depth) {
                break;
            }
            let item = self.html_blocks(item, depth + 1);
            if !item.is_empty() {
                rows.push(item);
            }
        }
        (!rows.is_empty()).then_some(HtmlBlock::List {
            ordered,
            items: rows,
        })
    }

    fn source(&mut self, url: &str) -> Option<HtmlBlock> {
        if !safe_target(url) {
            return None;
        }
        let label = self.text(url);
        // Unlike an ordinary link, Source has no independent display label.
        (label == url).then(|| HtmlBlock::Source {
            url: url.to_owned(),
        })
    }

    fn html_inlines(&mut self, nodes: &[HtmlInline], depth: usize) -> Vec<HtmlInline> {
        let mut output = Vec::new();
        for node in nodes {
            if !self.visit(depth) {
                break;
            }
            match node {
                HtmlInline::Text(text) => push_text(&mut output, self.text(text), HtmlInline::Text),
                HtmlInline::Verbatim(text) => {
                    push_text(&mut output, self.text(text), HtmlInline::Verbatim)
                }
                HtmlInline::Code(text) => push_text(&mut output, self.text(text), HtmlInline::Code),
                HtmlInline::Break => output.push(self.visible_break()),
                HtmlInline::Emoji { name } => output.push(self.emoji(name, true)),
                HtmlInline::Bold(children)
                | HtmlInline::Italic(children)
                | HtmlInline::Strike(children) => {
                    let children = self.html_inlines(children, depth + 1);
                    if !children.is_empty() {
                        output.push(match node {
                            HtmlInline::Bold(_) => HtmlInline::Bold(children),
                            HtmlInline::Italic(_) => HtmlInline::Italic(children),
                            _ => HtmlInline::Strike(children),
                        });
                    }
                }
                HtmlInline::Link { url, children } => {
                    let children = self.html_inlines(children, depth + 1);
                    self.push_link(&mut output, url, children);
                }
                HtmlInline::Mention {
                    acct,
                    external_url,
                    children,
                } => {
                    let children = self.html_inlines(children, depth + 1);
                    self.push_mention(
                        &mut output,
                        acct.as_deref(),
                        external_url.as_deref(),
                        children,
                    );
                }
            }
        }
        output
    }
}

fn safe_target(url: &str) -> bool {
    url.len() <= MAX_LINK_BYTES && is_safe_url(url)
}

fn mention_expansion(acct: Option<&str>, children: &[HtmlInline]) -> usize {
    let Some(label) = plain_label(children).filter(|label| !label.trim().is_empty()) else {
        return 0;
    };
    let (name, host, suffix) = mention_parts(acct, &label);
    let visible = name.chars().count()
        + host.map_or(0, |host| host.chars().count())
        + suffix.map_or(0, |suffix| 1 + suffix.chars().count());
    visible.saturating_sub(label.chars().count())
}

fn code_block(text: &str) -> Option<HtmlBlock> {
    (!text.is_empty()).then(|| HtmlBlock::Code {
        text: text.to_owned(),
    })
}

fn push_text(output: &mut Vec<HtmlInline>, text: &str, wrap: fn(String) -> HtmlInline) {
    if !text.is_empty() {
        output.push(wrap(text.to_owned()));
    }
}

// A clipped link/mention may lose its navigation target, but its label is
// still protected. Formatting survives; only text leaves change eligibility.
fn protect_label(mut node: HtmlInline) -> HtmlInline {
    fn protect(node: &mut HtmlInline) {
        match node {
            HtmlInline::Text(text) => *node = HtmlInline::Verbatim(std::mem::take(text)),
            HtmlInline::Bold(children)
            | HtmlInline::Italic(children)
            | HtmlInline::Strike(children) => {
                children.iter_mut().for_each(protect);
            }
            _ => {}
        }
    }
    protect(&mut node);
    node
}

fn flush_paragraph(output: &mut Vec<HtmlBlock>, inline: &mut Vec<HtmlInline>) {
    if !inline.is_empty() {
        output.push(HtmlBlock::Paragraph {
            children: std::mem::take(inline),
        });
    }
}

struct MfmExcerpt<'a> {
    budget: Budget,
    limited: bool,
    emojis: &'a HashSet<String>,
    author_host: Option<&'a str>,
    local_domain: &'a str,
    mention_urls: &'a BTreeMap<String, String>,
}

impl MfmExcerpt<'_> {
    fn blocks(&mut self, nodes: &[Node], depth: usize, output: &mut Vec<HtmlBlock>) {
        let mut inline = Vec::new();
        for node in nodes {
            if !self.budget.visit(depth) {
                break;
            }
            match node {
                Node::Newline => {
                    let line = self.budget.visible_break();
                    if matches!(inline.last(), Some(HtmlInline::Break)) {
                        inline.pop();
                        flush_paragraph(output, &mut inline);
                    } else if !inline.is_empty() {
                        inline.push(line);
                    }
                }
                Node::Quote(children) => {
                    flush_paragraph(output, &mut inline);
                    let mut blocks = Vec::new();
                    self.blocks(children, depth + 1, &mut blocks);
                    if !blocks.is_empty() {
                        output.push(HtmlBlock::Quote { children: blocks });
                    }
                }
                Node::CodeBlock { code, .. } => {
                    flush_paragraph(output, &mut inline);
                    output.extend(code_block(self.budget.text(code)));
                }
                Node::Center(children) => {
                    flush_paragraph(output, &mut inline);
                    self.blocks(children, depth + 1, output);
                }
                _ => self.inline(node, depth, &mut inline),
            }
        }
        flush_paragraph(output, &mut inline);
    }

    fn inlines(&mut self, nodes: &[Node], depth: usize, output: &mut Vec<HtmlInline>) {
        for node in nodes {
            if !self.budget.visit(depth) {
                break;
            }
            self.inline(node, depth, output);
        }
    }

    fn inline(&mut self, node: &Node, depth: usize, output: &mut Vec<HtmlInline>) {
        match node {
            Node::Text(text) if !self.limited => {
                push_text(output, self.budget.text(text), HtmlInline::Text)
            }
            Node::Text(text) | Node::Plain(text) | Node::UnicodeEmoji(text) => {
                push_text(output, self.budget.text(text), HtmlInline::Verbatim);
            }
            Node::InlineCode(text) | Node::CodeBlock { code: text, .. } => {
                push_text(output, self.budget.text(text), HtmlInline::Code);
            }
            Node::Newline => output.push(self.budget.visible_break()),
            Node::Hashtag(tag) => output.push(self.budget.literal(&["#", tag])),
            Node::CustomEmoji(name) => {
                let backed = is_emoji_name(name) && self.emojis.contains(name);
                output.push(self.budget.emoji(name, backed));
            }
            Node::Mention(label) => self.mention(output, label),

            Node::Small(children)
            | Node::Function { children, .. }
            | Node::Center(children)
            | Node::Quote(children) => self.inlines(children, depth + 1, output),
            Node::Bold(children) | Node::Italic(children) | Node::Strike(children) => {
                let mut inline = Vec::new();
                self.inlines(children, depth + 1, &mut inline);
                if !inline.is_empty() {
                    output.push(match node {
                        Node::Bold(_) => HtmlInline::Bold(inline),
                        Node::Italic(_) => HtmlInline::Italic(inline),
                        _ => HtmlInline::Strike(inline),
                    });
                }
            }
            Node::Link { url, children, .. } => {
                let mut inline = Vec::new();
                self.inlines(children, depth + 1, &mut inline);
                self.budget.push_link(output, url, inline);
            }
            Node::Url(url) => {
                let label = self.budget.text(url);
                self.budget
                    .push_link(output, url, vec![HtmlInline::Text(label.to_owned())]);
            }
        }
    }

    fn mention(&mut self, output: &mut Vec<HtmlInline>, label: &str) {
        let text = self.budget.text(label);
        if text != label {
            push_text(output, text, HtmlInline::Verbatim);
            return;
        }
        // Match the full MFM view's normalization and guest lookup, using only
        // the declaration-backed URLs that hydration already collected.
        let acct = mention_acct(label, self.author_host, self.local_domain);
        let guest_url = acct.as_ref().and_then(|acct| self.mention_urls.get(acct));
        self.budget.push_mention(
            output,
            acct.as_deref(),
            guest_url.map(String::as_str),
            vec![HtmlInline::Text(text.to_owned())],
        );
    }
}

#[cfg(test)]
mod tests;
