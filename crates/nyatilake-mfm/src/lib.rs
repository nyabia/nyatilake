//! Shared MFM syntax, plain text and safe HTML. Store the original MFM, not this AST.
//!
//! This is an independently implemented MVP subset, not mfm-js conformance.
//! Winnow combinators own the grammar, backtracking and recursive delimiters;
//! input-local budgets bound work on both native and WASM targets.
//! Syntax reference: https://github.com/misskey-dev/mfm.js/blob/develop/docs/syntax.md
//! Unsupported/malformed syntax stays text. A caller can resolve custom emoji
//! shortcodes after parsing.

mod effects;
mod parser;
mod render;

#[cfg(test)]
mod tests;

pub use effects::{Effect, FUNCTION_HEADERS, STYLES};
pub use parser::{
    is_valid_acct, parse, MAX_ACCT_BYTES, MAX_ANIMATIONS, MAX_DEPTH, MAX_INPUT_BYTES, MAX_NODES,
};
pub use render::{
    custom_emoji_names, is_display_emoji, is_safe_url, layout_nodes, plain_text, to_html,
    to_plain_text, visit_text, TextPart,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub nodes: Vec<Node>,
    /// A resource limit stopped formatting; source is preserved as literal text.
    pub limited: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(String),
    Newline,
    Plain(String),
    Bold(Vec<Node>),
    Italic(Vec<Node>),
    Strike(Vec<Node>),
    Small(Vec<Node>),
    InlineCode(String),
    CodeBlock {
        code: String,
        language: Option<String>,
    },
    Link {
        url: String,
        children: Vec<Node>,
        silent: bool,
    },
    Url(String),
    /// The literal @user or @user@host; resolution belongs to the application.
    Mention(String),
    /// Tag without the leading #. This is not a route or an authorization result.
    Hashtag(String),
    CustomEmoji(String),
    UnicodeEmoji(String),
    Quote(Vec<Node>),
    Center(Vec<Node>),
    Function {
        effect: Effect,
        children: Vec<Node>,
    },
}
