use std::cell::Cell;

use unicode_segmentation::UnicodeSegmentation;
use winnow::{
    combinator::{alt, delimited, eof, opt, peek, preceded, repeat, repeat_till, separated},
    error::{ContextError, ErrMode},
    stream::Stateful,
    token::{any, literal, take_till, take_until, take_while},
    ModalResult, Parser,
};

use crate::{effects::parse_effect, is_safe_url, Document, Node};

pub const MAX_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_DEPTH: usize = 16;
/// Maximum interpreted tokens, including speculative parses during backtracking.
pub const MAX_NODES: usize = 4096;
pub const MAX_ANIMATIONS: usize = 32;
pub const MAX_ACCT_BYTES: usize = 320;

/// Complete editor input may contain unfinished MFM. Ordinary grammar failures
/// backtrack into literal text. A resource limit cuts off every alternative and
/// returns the original document without losing bytes.
pub fn parse(source: &str) -> Document {
    if source.len() > MAX_INPUT_BYTES {
        return literal_document(source);
    }
    let budget = Budget {
        work: Cell::new(source.len().saturating_mul(48).max(256)),
        nodes: Cell::new(0),
        animations: Cell::new(0),
        limited: Cell::new(false),
    };
    match sequence.parse_next(&mut input(source, &budget, 0, true, true)) {
        Ok(nodes) => Document {
            nodes,
            limited: budget.limited.get(),
        },
        Err(_) => literal_document(source),
    }
}

fn literal_document(source: &str) -> Document {
    Document {
        nodes: vec![Node::Text(source.into())],
        limited: true,
    }
}

#[derive(Debug)]
struct Budget {
    work: Cell<usize>,
    nodes: Cell<usize>,
    animations: Cell<usize>,
    limited: Cell<bool>,
}

impl Budget {
    fn exhausted<T>(&self) -> ModalResult<T> {
        self.limited.set(true);
        Err(ErrMode::Cut(ContextError::new()))
    }

    fn charge(&self, amount: usize) -> ModalResult<()> {
        let Some(remaining) = self.work.get().checked_sub(amount) else {
            return self.exhausted();
        };
        self.work.set(remaining);
        Ok(())
    }

    fn animation(&self, effect: &crate::Effect) -> bool {
        if !effect.is_animated() {
            return true;
        }
        if self.animations.get() >= MAX_ANIMATIONS {
            self.limited.set(true);
            return false;
        }
        self.animations.set(self.animations.get() + 1);
        true
    }
}

#[derive(Clone, Copy, Debug)]
struct Scope<'s, 'b> {
    source: &'s str,
    budget: &'b Budget,
    depth: usize,
    blocks: bool,
    links: bool,
}

// Stateful checkpoints restore input, not the budget: failed alternatives must
// still pay for their work. No process-global parser configuration is needed.
type Input<'s, 'b> = Stateful<&'s str, Scope<'s, 'b>>;

fn input<'s, 'b>(
    source: &'s str,
    budget: &'b Budget,
    depth: usize,
    blocks: bool,
    links: bool,
) -> Input<'s, 'b> {
    Stateful {
        input: source,
        state: Scope {
            source,
            budget,
            depth,
            blocks,
            links,
        },
    }
}

fn mismatch<T>() -> ModalResult<T> {
    Err(ErrMode::Backtrack(ContextError::new()))
}

fn sequence(i: &mut Input<'_, '_>) -> ModalResult<Vec<Node>> {
    repeat(0.., node)
        .fold(Vec::new, |mut nodes, next| {
            push_node(&mut nodes, next);
            nodes
        })
        .parse_next(i)
}

fn previous(i: &Input<'_, '_>) -> Option<char> {
    i.state.source[..i.state.source.len() - i.input.len()]
        .chars()
        .next_back()
}

fn node(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if i.input.is_empty() {
        return mismatch();
    }
    i.state.budget.charge(1)?;
    let result = alt((
        newline.value(Node::Newline),
        block,
        literal_region,
        formatting,
        function,
        link,
        entity,
        raw_text,
    ))
    .parse_next(i)?;
    if !matches!(result, Node::Text(_)) {
        let count = i.state.budget.nodes.get() + 1;
        if count > MAX_NODES {
            return i.state.budget.exhausted();
        }
        i.state.budget.nodes.set(count);
    }
    Ok(result)
}

fn newline<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    alt(("\r\n", "\n", "\r")).parse_next(i)
}

fn nested_sequence(
    source: &str,
    scope: Scope<'_, '_>,
    blocks: bool,
    links: bool,
) -> ModalResult<Vec<Node>> {
    if scope.depth + 1 >= MAX_DEPTH {
        return scope.budget.exhausted();
    }
    sequence.parse_next(&mut input(
        source,
        scope.budget,
        scope.depth + 1,
        blocks,
        links,
    ))
}

// A terminator is checked between complete child productions. Code/plain text
// consumes embedded closing markers before they can close the enclosing node.
fn children_until(i: &mut Input<'_, '_>, close: &'static str) -> ModalResult<Vec<Node>> {
    if i.state.depth + 1 >= MAX_DEPTH {
        return i.state.budget.exhausted();
    }
    let parent = i.state;
    i.state.depth += 1;
    i.state.blocks = false;
    let result: ModalResult<(Vec<Node>, &str)> =
        repeat_till(0.., node, peek(literal(close))).parse_next(i);
    i.state = parent;
    result.map(|(nodes, _)| merge_text(nodes))
}

fn block(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if !i.state.blocks || previous(i).is_some_and(|c| !matches!(c, '\n' | '\r')) {
        return mismatch();
    }
    alt((fenced_code, quote, center)).parse_next(i)
}

fn fenced_code(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if !i.input.starts_with("```") {
        return mismatch();
    }
    // An unfinished fence is one literal region, never interpreted markup.
    alt((
        complete_fence,
        remainder.map(|s: &str| Node::Text(s.into())),
    ))
    .parse_next(i)
}

fn complete_fence(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    "```".parse_next(i)?;
    let language = take_till(0.., ['\r', '\n']).parse_next(i)?;
    newline.parse_next(i)?;
    let body: &str = repeat_till(0.., source_line, fence_end)
        .map(|((), ()): ((), ())| ())
        .take()
        .parse_next(i)?;
    let body = &body[..body.len() - 3];
    let code = body
        .strip_suffix("\r\n")
        .or_else(|| body.strip_suffix(['\n', '\r']))
        .unwrap_or(body);
    let language = language.trim();
    Ok(Node::CodeBlock {
        code: code.into(),
        language: (!language.is_empty()).then(|| language.into()),
    })
}

fn fence_end(i: &mut Input<'_, '_>) -> ModalResult<()> {
    ("```", peek(alt((newline.void(), eof.void()))))
        .void()
        .parse_next(i)
}

fn source_line(i: &mut Input<'_, '_>) -> ModalResult<()> {
    let line = (take_till(0.., ['\r', '\n']), newline)
        .take()
        .parse_next(i)?;
    i.state.budget.charge(line.len())
}

fn quote(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let lines: Vec<&str> = separated(
        1..,
        preceded(('>', opt(' ')), take_till(0.., ['\r', '\n'])),
        newline,
    )
    .parse_next(i)?;
    let inner = lines.join("\n");
    i.state.budget.charge(inner.len() + lines.len())?;
    nested_sequence(&inner, i.state, true, i.state.links).map(Node::Quote)
}

fn center(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let (_, _, mut children, _) = (
        "<center>",
        opt(newline),
        |i: &mut Input<'_, '_>| children_until(i, "</center>"),
        "</center>",
    )
        .parse_next(i)?;
    peek(alt((newline.void(), eof.void()))).parse_next(i)?;
    if matches!(children.last(), Some(Node::Newline)) {
        children.pop();
    }
    if children.is_empty() {
        return mismatch();
    }
    Ok(Node::Center(children))
}

fn literal_region(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    alt((
        plain.map(|s: &str| Node::Plain(s.into())),
        inline_code.map(|s: &str| Node::InlineCode(s.into())),
        formula.map(|s: &str| Node::Text(s.into())),
    ))
    .parse_next(i)
}

fn plain<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    delimited(
        "<plain>",
        |i: &mut Input<'s, '_>| scanned_until(i, "</plain>"),
        "</plain>",
    )
    .parse_next(i)
}

fn inline_code<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    let code = delimited('`', take_till(1.., ['`', '\r', '\n']), '`').parse_next(i)?;
    i.state.budget.charge(code.len())?;
    Ok(code)
}

fn formula<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    alt((
        delimited(
            "\\(",
            |i: &mut Input<'s, '_>| scanned_until(i, "\\)"),
            "\\)",
        ),
        delimited(
            "\\[",
            |i: &mut Input<'s, '_>| scanned_until(i, "\\]"),
            "\\]",
        ),
    ))
    .take()
    .parse_next(i)
}

// Substring search pays for examined bytes even when no terminator exists.
fn scanned_until<'s>(i: &mut Input<'s, '_>, close: &'static str) -> ModalResult<&'s str> {
    let available = i.input.len();
    let found: ModalResult<&str> = take_until(0.., close).parse_next(i);
    let examined = found.as_ref().map_or(available, |s| s.len() + close.len());
    i.state.budget.charge(examined)?;
    found
}

fn formatting(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    alt((
        alt((
            |i: &mut Input<'_, '_>| tag(i, "<b>", "</b>", Node::Bold),
            |i: &mut Input<'_, '_>| tag(i, "<i>", "</i>", Node::Italic),
            |i: &mut Input<'_, '_>| tag(i, "<s>", "</s>", Node::Strike),
            |i: &mut Input<'_, '_>| tag(i, "<small>", "</small>", Node::Small),
        )),
        alt((
            |i: &mut Input<'_, '_>| marked(i, "***", 4),
            |i: &mut Input<'_, '_>| marked(i, "**", 0),
            |i: &mut Input<'_, '_>| marked(i, "__", 0),
            |i: &mut Input<'_, '_>| marked(i, "~~", 2),
            |i: &mut Input<'_, '_>| marked(i, "*", 1),
            |i: &mut Input<'_, '_>| marked(i, "_", 1),
        )),
    ))
    .parse_next(i)
}

fn tag(
    i: &mut Input<'_, '_>,
    open: &'static str,
    close: &'static str,
    wrap: fn(Vec<Node>) -> Node,
) -> ModalResult<Node> {
    delimited(
        open,
        |i: &mut Input<'_, '_>| children_until(i, close),
        close,
    )
    .map(wrap)
    .parse_next(i)
}

fn marked(i: &mut Input<'_, '_>, marker: &'static str, kind: u8) -> ModalResult<Node> {
    if kind == 1 && previous(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
        return mismatch();
    }

    let start = i.input;
    let children = delimited(
        marker,
        |i: &mut Input<'_, '_>| children_until(i, marker),
        marker,
    )
    .parse_next(i)?;
    let raw = &start[..start.len() - i.input.len()];
    let inner = &raw[marker.len()..raw.len() - marker.len()];

    if inner.is_empty()
        || ((kind == 1 || marker == "__")
            && !inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '\t')))
        || (kind == 2 && inner.contains(['\r', '\n', '~']))
    {
        return mismatch();
    }
    Ok(match kind {
        0 => Node::Bold(children),
        1 => Node::Italic(children),
        2 => Node::Strike(children),
        _ => {
            let effect = parse_effect("tada").expect("built-in effect");
            if i.state.budget.animation(&effect) {
                Node::Function { effect, children }
            } else {
                Node::Text(raw.into())
            }
        }
    })
}

// Recursive source-region grammar keeps unsupported functions/unsafe links
// literal as a whole, including nested formatting. Code/plain regions are opaque.
fn balanced<'s>(i: &mut Input<'s, '_>, open: char, close: char) -> ModalResult<&'s str> {
    delimited(
        open,
        |i: &mut Input<'s, '_>| balanced_contents(i, open, close),
        close,
    )
    .take()
    .parse_next(i)
}

fn balanced_contents(i: &mut Input<'_, '_>, open: char, close: char) -> ModalResult<()> {
    if i.state.depth + 1 >= MAX_DEPTH {
        return i.state.budget.exhausted();
    }
    let parent = i.state;
    i.state.depth += 1;
    let result: ModalResult<((), char)> = repeat_till(
        0..,
        alt((
            plain.void(),
            inline_code.void(),
            |i: &mut Input<'_, '_>| balanced(i, open, close).map(|_| ()),
            charged_char.void(),
        )),
        peek(close),
    )
    .parse_next(i);
    i.state = parent;
    result.map(|_| ())
}

fn charged_char(i: &mut Input<'_, '_>) -> ModalResult<char> {
    let ch = any.parse_next(i)?;
    i.state.budget.charge(ch.len_utf8())?;
    Ok(ch)
}

fn function<'s>(i: &mut Input<'s, '_>) -> ModalResult<Node> {
    let raw = preceded('$', |i: &mut Input<'s, '_>| balanced(i, '[', ']'))
        .take()
        .parse_next(i)?;
    let body = &raw[2..raw.len() - 1];
    let mut header_input = input(body, i.state.budget, i.state.depth, false, i.state.links);
    let header: ModalResult<(&str, char)> =
        (take_till(1.., char::is_whitespace), ' ').parse_next(&mut header_input);
    let Ok((header, _)) = header else {
        return Ok(Node::Text(raw.into()));
    };
    let Some(effect) = parse_effect(header) else {
        return Ok(Node::Text(raw.into()));
    };
    if header_input.input.is_empty() || !i.state.budget.animation(&effect) {
        return Ok(Node::Text(raw.into()));
    }
    let children = nested_sequence(header_input.input, i.state, false, i.state.links)?;
    Ok(Node::Function { effect, children })
}

fn link(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if !i.state.links {
        return mismatch();
    }
    alt((markdown_link, enclosed_url, bare_url)).parse_next(i)
}

fn markdown_link(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let start = i.input;
    let silent = opt('?').parse_next(i)?.is_some();
    let label = balanced(i, '[', ']')?;
    let destination = balanced(i, '(', ')')?;
    let url = &destination[1..destination.len() - 1];
    if !is_safe_url(url) {
        return Ok(Node::Text(start[..start.len() - i.input.len()].into()));
    }
    let children = nested_sequence(&label[1..label.len() - 1], i.state, false, false)?;
    Ok(Node::Link {
        url: url.into(),
        children,
        silent,
    })
}

fn enclosed_url<'s>(i: &mut Input<'s, '_>) -> ModalResult<Node> {
    let url = delimited('<', |i: &mut Input<'s, '_>| scanned_until(i, ">"), '>')
        .verify(|url: &str| is_safe_url(url))
        .parse_next(i)?;
    Ok(Node::Url(url.into()))
}

fn url_segment(i: &mut Input<'_, '_>) -> ModalResult<()> {
    alt((
        |i: &mut Input<'_, '_>| {
            if !i.input.starts_with('(') {
                return mismatch();
            }
            if i.state.depth + 1 >= MAX_DEPTH {
                return i.state.budget.exhausted();
            }
            let parent = i.state;
            i.state.depth += 1;
            let result =
                delimited('(', repeat(0.., url_segment).map(|(): ()| ()), ')').parse_next(i);
            i.state = parent;
            result
        },
        take_while(1.., |ch: char| {
            !ch.is_whitespace()
                && !matches!(ch, '(' | ')' | '<' | '>' | '"' | '\'' | '`' | '[' | ']')
        })
        .void(),
    ))
    .parse_next(i)
}

fn bare_url(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let start = i.input;
    let raw = (
        alt(("https://", "http://")),
        repeat(0.., url_segment).map(|(): ()| ()),
    )
        .take()
        .parse_next(i)?;
    i.state.budget.charge(raw.len())?;
    let url = raw.trim_end_matches(['.', ',']);
    if !is_safe_url(url) {
        return mismatch();
    }
    // Trailing punctuation belongs to surrounding prose.
    i.input = &start[url.len()..];
    Ok(Node::Url(url.into()))
}

fn account<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    let name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    (
        take_while(1.., name),
        repeat(0.., (take_while(1.., ['-', '.']), take_while(1.., name))).map(|(): ()| ()),
    )
        .take()
        .parse_next(i)
}

fn entity(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    alt((mention, hashtag, custom_emoji, unicode_emoji)).parse_next(i)
}

fn mention_host<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    alt((
        account,
        delimited(
            '[',
            take_while(1.., |c: char| {
                c.is_ascii_hexdigit() || matches!(c, ':' | '.')
            }),
            ']',
        )
        .take(),
    ))
    .parse_next(i)
}

/// `user[@host][:port]`, the acct suffix of a mention token, without the `@` sigil.
fn acct<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    (
        account,
        opt((
            '@',
            mention_host,
            opt((':', take_while(1.., |c: char| c.is_ascii_digit()))),
        )),
    )
        .take()
        .parse_next(i)
}

/// Checks a bare acct (`user` or `user@host[:port]`) against the exact mention
/// grammar, so handle validation and mention parsing never disagree.
pub fn is_valid_acct(source: &str) -> bool {
    if source.is_empty() || source.len() > MAX_ACCT_BYTES {
        return false;
    }
    let budget = Budget {
        work: Cell::new(256),
        nodes: Cell::new(0),
        animations: Cell::new(0),
        limited: Cell::new(false),
    };
    (acct, eof)
        .take()
        .parse_next(&mut input(source, &budget, 0, false, true))
        .is_ok()
}

fn mention(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if !i.state.links || previous(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
        return mismatch();
    }
    ('@', acct, winnow::combinator::not('@'))
        .take()
        .map(|s: &str| Node::Mention(s.into()))
        .parse_next(i)
}

fn hashtag(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    if previous(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
        return mismatch();
    }
    preceded(
        '#',
        take_while(1.., |c: char| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .verify(|s: &str| !s.chars().all(|c| c.is_ascii_digit())),
    )
    .map(|s: &str| Node::Hashtag(s.into()))
    .parse_next(i)
}

fn custom_emoji(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    delimited(
        ':',
        take_while(1.., |c: char| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')
        }),
        ':',
    )
    .map(|s: &str| Node::CustomEmoji(s.into()))
    .parse_next(i)
}

fn unicode_emoji(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let Some(first) = i.input.chars().next() else {
        return mismatch();
    };
    if !is_emoji_start(first) && !matches!(first, '#' | '*' | '0'..='9') {
        return mismatch();
    }
    let Some(grapheme) = i.input.graphemes(true).next() else {
        return mismatch();
    };
    if !is_emoji_start(first) && !grapheme.contains('\u{20e3}') {
        return mismatch();
    }
    literal(grapheme)
        .map(|s: &str| Node::UnicodeEmoji(s.into()))
        .parse_next(i)
}

fn raw_text(i: &mut Input<'_, '_>) -> ModalResult<Node> {
    let text = (
        any,
        take_while(0.., |c: char| {
            !is_emoji_start(c)
                && !matches!(
                    c,
                    '\r' | '\n'
                        | '<'
                        | '>'
                        | '`'
                        | '\\'
                        | '$'
                        | '*'
                        | '_'
                        | '~'
                        | '['
                        | ']'
                        | '?'
                        | 'h'
                        | '@'
                        | '#'
                        | ':'
                        | '0'..='9'
                )
        }),
    )
        .take()
        .parse_next(i)?;

    i.state.budget.charge(text.len())?;
    Ok(Node::Text(text.into()))
}

fn remainder<'s>(i: &mut Input<'s, '_>) -> ModalResult<&'s str> {
    take_while(0.., |_: char| true).parse_next(i)
}

fn merge_text(nodes: Vec<Node>) -> Vec<Node> {
    let mut merged = Vec::with_capacity(nodes.len());
    for node in nodes {
        push_node(&mut merged, node);
    }
    merged
}

fn push_node(nodes: &mut Vec<Node>, node: Node) {
    if let (Some(Node::Text(previous)), Node::Text(next)) = (nodes.last_mut(), &node) {
        previous.push_str(next);
    } else {
        nodes.push(node);
    }
}

fn is_emoji_start(ch: char) -> bool {
    matches!(ch as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf | 0x2300..=0x23ff | 0x2b05..=0x2b07 | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 | 0x00a9 | 0x00ae | 0x203c | 0x2049 | 0x2122 | 0x2139 | 0x3030 | 0x303d | 0x3297 | 0x3299)
}
