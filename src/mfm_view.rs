//! SSR and live composer preview use the same Rust AST. Dioxus escapes text and
//! attributes; user input never enters `dangerous_inner_html`.
use crate::models::{
    is_emoji_name, mention_acct, EmojiOccurrence, HtmlBlock, HtmlBody, HtmlInline,
};
use crate::ui::{local_domain, profile_link, AppState, EmojiText, Twemoji};
use dioxus::prelude::*;
use nyatilake_mfm::{is_safe_url, parse, Document, Node, STYLES};
use std::collections::BTreeMap;

/// Mount once at the application root, not once for every note.
#[component]
pub fn MfmStyles() -> Element {
    rsx! { document::Style { "{STYLES}" } }
}

#[component]
pub fn Mfm(
    text: String,
    #[props(default)] body_emojis: Vec<String>,
    remote_emoji_note_id: Option<String>,
    /// Host of the note author: an unqualified `@user` in a remote note is relative
    /// to that origin, not to us. `None` renders mentions as a local author wrote them.
    #[props(default)]
    author_host: Option<String>,
) -> Element {
    let parsed = use_memo(use_reactive(&text, |value| parse(&value)));
    let document = parsed.read().clone();
    rsx! {
        div { class: "mfm", {render_nodes(&document.nodes, &body_emojis, remote_emoji_note_id.as_deref(), author_host.as_deref(), None)} }
    }
}

/// Renders an already parsed document, so one parse can also feed link collection.
#[component]
pub fn MfmParsed(
    document: Document,
    #[props(default)] body_emojis: Vec<String>,
    remote_emoji_note_id: Option<String>,
    #[props(default)] author_host: Option<String>,
    #[props(default)] mfm_mention_urls: BTreeMap<String, String>,
) -> Element {
    let guest_urls = (!mfm_mention_urls.is_empty()
        && !try_consume_context::<AppState>().is_some_and(|state| (state.account)().is_some()))
        .then_some(&mfm_mention_urls);
    rsx! {
        div { class: "mfm", {render_nodes(&document.nodes, &body_emojis, remote_emoji_note_id.as_deref(), author_host.as_deref(), guest_urls)} }
    }
}

/// Destinations the rendered document presents as links, in order, without
/// duplicates. Silent links, code and plain text are excluded: they are not shown
/// as destinations.
pub fn document_links(document: &Document) -> Vec<String> {
    let mut urls = Vec::new();
    collect_document_links(&document.nodes, &mut urls);
    urls
}

fn collect_document_links(nodes: &[Node], urls: &mut Vec<String>) {
    for node in nodes {
        match node {
            Node::Link {
                url,
                children,
                silent,
            } => {
                if !silent && is_safe_url(url) && !urls.iter().any(|seen| seen == url) {
                    urls.push(url.clone());
                }
                collect_document_links(children, urls);
            }
            Node::Url(url) => {
                if is_safe_url(url) && !urls.iter().any(|seen| seen == url) {
                    urls.push(url.clone());
                }
            }
            Node::Bold(children)
            | Node::Italic(children)
            | Node::Strike(children)
            | Node::Small(children)
            | Node::Quote(children)
            | Node::Center(children) => collect_document_links(children, urls),
            Node::Function { children, .. } => collect_document_links(children, urls),
            _ => {}
        }
    }
}

/// Typed projection of a remote HTML body. No original markup reaches the page,
/// so text escapes naturally and only permitted nodes render.
#[component]
pub fn HtmlBodyView(body: HtmlBody, remote_emoji_note_id: Option<String>) -> Element {
    rsx! {
        div { class: "mfm html-body", {render_blocks(&body.blocks, remote_emoji_note_id.as_deref())} }
    }
}

fn render_blocks(blocks: &[HtmlBlock], remote: Option<&str>) -> Element {
    rsx! { for (index, block) in blocks.iter().enumerate() {
        Fragment { key: "{index}", {render_block(block, remote)} }
    } }
}

fn render_block(block: &HtmlBlock, remote: Option<&str>) -> Element {
    match block {
        HtmlBlock::Paragraph { children } => rsx! { p { {render_inlines(children, remote)} } },
        HtmlBlock::Quote { children } => rsx! { blockquote { {render_blocks(children, remote)} } },
        HtmlBlock::List { ordered, items } => {
            let rows = rsx! { for (index, item) in items.iter().enumerate() {
                li { key: "{index}", {render_blocks(item, remote)} }
            } };
            if *ordered {
                rsx! { ol { {rows} } }
            } else {
                rsx! { ul { {rows} } }
            }
        }
        HtmlBlock::Code { text } => rsx! { pre { code { "{text}" } } },
        HtmlBlock::Source { url } => rsx! { p { class: "note-source-link", a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", "{url}"
        } } },
    }
}

fn render_inlines(children: &[HtmlInline], remote: Option<&str>) -> Element {
    rsx! { for (index, child) in children.iter().enumerate() {
        Fragment { key: "{index}", {render_inline(child, remote)} }
    } }
}

fn render_inline(node: &HtmlInline, remote: Option<&str>) -> Element {
    match node {
        HtmlInline::Text(text) => rsx! { EmojiText { text: text.clone() } },
        HtmlInline::Break => rsx! { br {} },
        HtmlInline::Bold(children) => rsx! { strong { {render_inlines(children, remote)} } },
        HtmlInline::Italic(children) => rsx! { em { {render_inlines(children, remote)} } },
        HtmlInline::Strike(children) => rsx! { del { {render_inlines(children, remote)} } },
        HtmlInline::Code(text) => rsx! { code { "{text}" } },
        HtmlInline::Emoji { name } => rsx! { InlineCustomEmoji {
            key: "{name}", name: name.clone(), remote_emoji_note_id: remote.map(str::to_owned)
        } },
        HtmlInline::Link { url, children } => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_inlines(children, remote)}
        } },
        HtmlInline::Mention { external_url: Some(url), children, .. }
            if !try_consume_context::<AppState>().is_some_and(|state| (state.account)().is_some()) =>
        {
            rsx! { a {
                href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer",
                class: "mfm-mention", {render_inlines(children, remote)}
            } }
        }
        HtmlInline::Mention { acct: Some(acct), children, .. } => rsx! { Link {
            to: profile_link(acct.clone()), class: "mfm-mention", {render_inlines(children, remote)}
        } },
        HtmlInline::Mention {
            acct: None,
            children,
            ..
        } => rsx! { span {
            class: "mfm-mention", {render_inlines(children, remote)}
        } },
    }
}

#[component]
pub fn MfmPreview(text: String) -> Element {
    let parsed = use_memo(use_reactive(&text, |value| parse(&value)));
    let names = use_memo(move || {
        nyatilake_mfm::custom_emoji_names(&parsed.read())
            .into_iter()
            .filter(|name| is_emoji_name(name))
            .collect::<Vec<_>>()
            .join(",")
    });
    let matches = use_resource(move || async move {
        let request = names();
        if request.is_empty() {
            return Vec::new();
        }
        crate::api::emoji_matches(request).await.unwrap_or_default()
    });
    let images = matches().unwrap_or_default();
    rsx! {
        div { class: "mfm", {render_nodes(&parsed.read().nodes, &images, None, None, None)} }
    }
}

#[component]
pub fn ExcerptWithEmojis(
    text: String,
    emojis: Vec<EmojiOccurrence>,
    remote_emoji_note_id: Option<String>,
) -> Element {
    let mut end = 0;
    let mut parts = Vec::new();
    for emoji in emojis {
        let token = emoji.token();
        let Some(suffix) = text.get(emoji.start..).and_then(|s| s.strip_prefix(&token)) else {
            continue;
        };
        let Some(before) = text.get(end..emoji.start) else {
            continue;
        };
        parts.push(rsx! { EmojiText { text: before } InlineCustomEmoji { name: emoji.name, remote_emoji_note_id: remote_emoji_note_id.clone() } });
        end = text.len() - suffix.len();
    }
    let tail = &text[end..];
    rsx! { {parts.into_iter()} EmojiText { text: tail.to_owned() } }
}

#[component]
fn InlineCustomEmoji(name: String, remote_emoji_note_id: Option<String>) -> Element {
    let mut failed = use_signal(|| false);
    let shortcode = format!(":{name}:");
    let src = match remote_emoji_note_id {
        Some(id) => format!("/remote-note-emoji-icons/{id}/{name}"),
        None => format!("/emoji-icons/{name}"),
    };
    rsx! {
        if failed() || !is_emoji_name(&name) {
            span { class: "mfm-custom-emoji", "{shortcode}" }
        } else {
            img { class: "inline-custom-emoji", src, alt: "{shortcode}",
                title: "{shortcode}", onerror: move |_| failed.set(true)
            }
        }
    }
}

fn render_nodes(
    nodes: &[Node],
    images: &[String],
    remote: Option<&str>,
    author: Option<&str>,
    guest_urls: Option<&BTreeMap<String, String>>,
) -> Element {
    rsx! { for (index, node) in nodes.iter().enumerate() {
        Fragment { key: "{index}", {render_node(node, images, remote, author, guest_urls)} }
    } }
}

fn render_node(
    node: &Node,
    images: &[String],
    remote: Option<&str>,
    author: Option<&str>,
    guest_urls: Option<&BTreeMap<String, String>>,
) -> Element {
    match node {
        Node::UnicodeEmoji(text) => rsx! { Twemoji { emoji: text.clone() } },
        Node::Text(text) | Node::Plain(text) => rsx! { EmojiText { text: text.clone() } },
        Node::Newline => rsx! { br {} },
        Node::Bold(children) => {
            rsx! { strong { {render_nodes(children, images, remote, author, guest_urls)} } }
        }
        Node::Italic(children) => rsx! { em { {render_nodes(children, images, remote, author, guest_urls)} } },
        Node::Strike(children) => rsx! { del { {render_nodes(children, images, remote, author, guest_urls)} } },
        Node::Small(children) => {
            rsx! { small { {render_nodes(children, images, remote, author, guest_urls)} } }
        }
        Node::InlineCode(text) => rsx! { code { "{text}" } },
        Node::CodeBlock { code, language } => rsx! { pre { code {
            "data-language": language.as_deref().unwrap_or(""), "{code}"
        } } },
        Node::Quote(children) => {
            rsx! { blockquote { {render_nodes(children, images, remote, author, guest_urls)} } }
        }
        Node::Center(children) => {
            rsx! { div { class: "mfm-center", {render_nodes(children, images, remote, author, guest_urls)} } }
        }
        // Only guests use the source's validated web link; signed-in readers can
        // use the internal profile's explicit discovery action if needed.
        Node::Mention(acct) => match mention_acct(acct, author, &local_domain()) {
            Some(handle) => {
                if let Some(url) = guest_urls.and_then(|urls| urls.get(&handle)) {
                    return rsx! { a {
                        href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer",
                        class: "mfm-mention", "{acct}"
                    } };
                }
                rsx! { Link { to: profile_link(handle), class: "mfm-mention", "{acct}" } }
            }
            None => rsx! { span { class: "mfm-mention", "{acct}" } },
        },
        Node::Hashtag(tag) => rsx! { span { class: "mfm-hashtag", "#{tag}" } },
        Node::CustomEmoji(name) if images.iter().any(|image| image == name) => {
            rsx! { InlineCustomEmoji { key: "{name}", name: name.clone(), remote_emoji_note_id: remote.map(str::to_owned) } }
        }
        Node::CustomEmoji(name) => rsx! { span {
            class: "mfm-custom-emoji", title: "커스텀 이모지: {name}", ":{name}:"
        } },
        Node::Url(url) if is_safe_url(url) => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", "{url}"
        } },
        Node::Url(url) => rsx! { "{url}" },
        Node::Link { url, children, .. } if is_safe_url(url) => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_nodes(children, images, remote, author, guest_urls)}
        } },
        Node::Link { children, .. } => render_nodes(children, images, remote, author, guest_urls),
        Node::Function { effect, children } => rsx! { span {
            class: effect.class(), style: effect.style(),
            tabindex: if effect.name() == "blur" { Some(0) } else { None },
            {render_nodes(children, images, remote, author, guest_urls)}
        } },
    }
}
