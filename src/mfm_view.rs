//! SSR and live composer preview use the same Rust AST. Dioxus escapes text and
//! attributes; user input never enters `dangerous_inner_html`.
use crate::api;
use crate::models::{
    is_emoji_name, mention_acct, EmojiOccurrence, HtmlBlock, HtmlBody, HtmlInline,
};
use crate::ui::{
    local_domain, profile_error_message, profile_link, AppState, EmojiText, Route, Twemoji,
};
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
    let guest_urls = (!mfm_mention_urls.is_empty()).then_some(&mfm_mention_urls);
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
        HtmlInline::Mention { acct, external_url, children } => rsx! {
            MentionLink { handle: acct.clone(), guest_url: external_url.clone(),
                {render_inlines(children, remote)}
            }
        },
    }
}

#[component]
fn MentionLink(handle: Option<String>, guest_url: Option<String>, children: Element) -> Element {
    let signed_in =
        try_consume_context::<AppState>().is_some_and(|state| state.account.read().is_some());
    if let Some(url) = guest_url.filter(|_| !signed_in) {
        return rsx! { a {
            href: url, target: "_blank", rel: "nofollow noopener noreferrer",
            class: "mfm-mention", {children}
        } };
    }
    let Some(handle) = handle else {
        return rsx! { span { class: "mfm-mention", {children} } };
    };
    if signed_in && handle.contains('@') {
        return rsx! { RemoteMentionLink { key: "{handle}", handle, {children} } };
    }
    rsx! { Link { to: profile_link(handle), class: "mfm-mention", {children} } }
}

#[component]
fn RemoteMentionLink(handle: String, children: Element) -> Element {
    let state = use_context::<AppState>();
    let to = profile_link(handle.clone());
    let app_profile = matches!(&to, Route::AppProfile { .. });
    let router = router();
    let mut pending = use_signal(|| false);
    let mut failure = use_signal(|| None::<String>);

    // Link keeps the href and delegates only unmodified primary activation
    // (including Enter). onclick_only suppresses its immediate router push.
    rsx! {
        Link { to, class: "mfm-mention", aria_busy: pending().then_some("true"),
            onclick_only: true, onclick: move |event: MouseEvent| {
                event.stop_propagation();
                if *pending.peek() || state.account.peek().is_none() { return; }
                let origin = router.full_route_string();
                let viewer = *state.viewer_revision.peek();
                let handle = handle.clone();
                pending.set(true);
                failure.set(None);
                spawn(async move {
                    let result = api::open_mentioned_profile(handle).await;
                    pending.set(false);
                    if router.full_route_string() != origin || *state.viewer_revision.peek() != viewer {
                        return;
                    }
                    match result {
                        Ok(username) => {
                            let target = if app_profile {
                                Route::AppProfile { username }
                            } else {
                                Route::ProfilePage { username }
                            };
                            if target.to_string() != origin {
                                router.push(target);
                            }
                        }
                        Err(error) => failure.set(Some(profile_error_message(&error))),
                    }
                });
            },
            {children}
        }
        if pending() {
            span { class: "mention-feedback", role: "status", "프로필 찾는 중…" }
        }
        if let Some(message) = failure() {
            span { class: "mention-feedback mention-error", role: "alert", "{message}" }
        }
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
        Node::Mention(acct) => {
            let handle = mention_acct(acct, author, &local_domain());
            let guest_url = handle.as_ref().and_then(|handle| guest_urls?.get(handle)).cloned();
            rsx! { MentionLink { handle, guest_url, "{acct}" } }
        }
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
