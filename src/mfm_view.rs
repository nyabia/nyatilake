//! SSR and live composer preview use the same Rust AST. Dioxus escapes text and
//! attributes; user input never enters `dangerous_inner_html`.
use crate::api;
use crate::models::{
    inline_label, is_emoji_name, mention_acct, mention_logo_host, mention_parts, plain_label,
    EmojiOccurrence, HtmlBlock, HtmlBody, HtmlInline,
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
    #[props(default)]
    mention_icons: BTreeMap<String, String>,
) -> Element {
    let parsed = use_memo(use_reactive(&text, |value| parse(&value)));
    let document = parsed.read().clone();
    rsx! {
        div { class: "mfm", {render_nodes(&document.nodes, &body_emojis, remote_emoji_note_id.as_deref(), author_host.as_deref(), None, &mention_icons)} }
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
    #[props(default)] mention_icons: BTreeMap<String, String>,
) -> Element {
    let guest_urls = (!mfm_mention_urls.is_empty()).then_some(&mfm_mention_urls);
    rsx! {
        div { class: "mfm", {render_nodes(&document.nodes, &body_emojis, remote_emoji_note_id.as_deref(), author_host.as_deref(), guest_urls, &mention_icons)} }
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

/// Where a mention's decorative logo comes from: this instance's bundled icon
/// for a resolved local account, else the peer's cached same-origin
/// `/site-icons` route. The route is keyed by the mentioned account's own
/// domain, never the note author's.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MentionLogo {
    Local,
    Peer(String),
}

/// Logo for a resolved mention handle. `None` when there is no resolved handle
/// and no domain to name, or when the peer has no cached icon, so no request is
/// made for it.
fn mention_logo(handle: Option<&str>, label: &str, icons: &BTreeMap<String, String>) -> Option<MentionLogo> {
    if handle.is_some_and(|handle| !handle.contains('@')) {
        return Some(MentionLogo::Local);
    }
    let host = mention_logo_host(handle, label)?;
    icons.get(&host).cloned().map(MentionLogo::Peer)
}

/// Typed projection of a remote HTML body. No original markup reaches the page,
/// so text escapes naturally and only permitted nodes render.
#[component]
pub fn HtmlBodyView(
    body: HtmlBody,
    remote_emoji_note_id: Option<String>,
    #[props(default)] mention_icons: BTreeMap<String, String>,
) -> Element {
    rsx! {
        div { class: "mfm html-body", {render_blocks(&body.blocks, remote_emoji_note_id.as_deref(), &mention_icons)} }
    }
}

fn render_blocks(blocks: &[HtmlBlock], remote: Option<&str>, icons: &BTreeMap<String, String>) -> Element {
    rsx! { for (index, block) in blocks.iter().enumerate() {
        Fragment { key: "{index}", {render_block(block, remote, icons)} }
    } }
}

fn render_block(block: &HtmlBlock, remote: Option<&str>, icons: &BTreeMap<String, String>) -> Element {
    match block {
        HtmlBlock::Paragraph { children } => rsx! { p { {render_inlines(children, remote, icons)} } },
        HtmlBlock::Quote { children } => rsx! { blockquote { {render_blocks(children, remote, icons)} } },
        HtmlBlock::List { ordered, items } => {
            let rows = rsx! { for (index, item) in items.iter().enumerate() {
                li { key: "{index}", {render_blocks(item, remote, icons)} }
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

fn render_inlines(children: &[HtmlInline], remote: Option<&str>, icons: &BTreeMap<String, String>) -> Element {
    rsx! { for (index, child) in children.iter().enumerate() {
        Fragment { key: "{index}", {render_inline(child, remote, icons)} }
    } }
}

fn render_inline(node: &HtmlInline, remote: Option<&str>, icons: &BTreeMap<String, String>) -> Element {
    match node {
        HtmlInline::Text(text) => rsx! { EmojiText { text: text.clone() } },
        HtmlInline::Break => rsx! { br {} },
        HtmlInline::Bold(children) => rsx! { strong { {render_inlines(children, remote, icons)} } },
        HtmlInline::Italic(children) => rsx! { em { {render_inlines(children, remote, icons)} } },
        HtmlInline::Strike(children) => rsx! { del { {render_inlines(children, remote, icons)} } },
        HtmlInline::Code(text) => rsx! { code { "{text}" } },
        HtmlInline::Emoji { name } => rsx! { InlineCustomEmoji {
            key: "{name}", name: name.clone(), remote_emoji_note_id: remote.map(str::to_owned)
        } },
        HtmlInline::Link { url, children } => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_inlines(children, remote, icons)}
        } },
        HtmlInline::Mention { acct, external_url, children } => {
            // A rich label keeps its markup; the logo still follows the resolved
            // handle's own domain, or the domain its flattened text names.
            let label = plain_label(children);
            let label_text = label.clone().unwrap_or_else(|| inline_label(children));
            let logo = mention_logo(acct.as_deref(), &label_text, icons);
            rsx! {
                MentionLink { handle: acct.clone(), guest_url: external_url.clone(),
                    label, logo, {render_inlines(children, remote, icons)}
                }
            }
        }
    }
}

#[component]
fn MentionLink(
    handle: Option<String>,
    guest_url: Option<String>,
    #[props(default)] label: Option<String>,
    #[props(default)] logo: Option<MentionLogo>,
    children: Element,
) -> Element {
    let signed_in =
        try_consume_context::<AppState>().is_some_and(|state| state.account.read().is_some());
    if let Some(url) = guest_url.filter(|_| !signed_in) {
        return rsx! { a {
            href: url, target: "_blank", rel: "nofollow noopener noreferrer",
            class: "mfm-mention", {mention_content(handle.as_deref(), label, logo, children)}
        } };
    }
    let Some(handle) = handle else {
        return rsx! { span { class: "mfm-mention",
            {mention_content(None, label, logo, children)}
        } };
    };
    if signed_in && handle.contains('@') {
        return rsx! { RemoteMentionLink { key: "{handle}", handle, label, logo, {children} } };
    }
    rsx! { Link { to: profile_link(handle.clone()), class: "mfm-mention",
        {mention_content(Some(&handle), label, logo, children)}
    } }
}

/// Label markup plus the decorative server logo. Only a plain label is split
/// into name and domain; rich source markup renders as-is with the logo after it.
fn mention_content(
    handle: Option<&str>,
    label: Option<String>,
    logo: Option<MentionLogo>,
    children: Element,
) -> Element {
    let parts = label
        .filter(|label| !label.trim().is_empty())
        .map(|label| mention_parts(handle, &label));
    rsx! {
        if let Some((name, domain, suffix)) = parts {
            span { class: "mfm-mention-name", "{name}" }
            if let Some(domain) = domain {
                span { class: "mfm-mention-domain", "{domain}" }
            }
            if let Some(suffix) = suffix {
                span { class: "mfm-mention-suffix", " {suffix}" }
            }
        } else {
            {children}
        }
        if let Some(logo) = logo {
            MentionLogoView { logo }
        }
    }
}

/// Decorative peer logo. A cached route that still fails removes the image
/// instead of leaving the browser's broken-image placeholder.
#[component]
fn MentionLogoView(logo: MentionLogo) -> Element {
    let mut failed = use_signal(|| false);
    rsx! {
        if !failed() {
            if let MentionLogo::Peer(src) = &logo {
                img { class: "mfm-mention-icon", src: "{src}", alt: "", aria_hidden: "true",
                    loading: "lazy", decoding: "async", referrerpolicy: "no-referrer",
                    onerror: move |_| failed.set(true)
                }
            } else {
                img { class: "mfm-mention-icon", src: asset!("/assets/icon.svg"), alt: "", aria_hidden: "true" }
            }
        }
    }
}

#[component]
fn RemoteMentionLink(
    handle: String,
    #[props(default)] label: Option<String>,
    #[props(default)] logo: Option<MentionLogo>,
    children: Element,
) -> Element {
    let state = use_context::<AppState>();
    let to = profile_link(handle.clone());
    let app_profile = matches!(&to, Route::AppProfile { .. });
    let router = router();
    let mut pending = use_signal(|| false);
    let mut failure = use_signal(|| None::<String>);
    let lookup_handle = handle.clone();

    // Link keeps the href and delegates only unmodified primary activation
    // (including Enter). onclick_only suppresses its immediate router push.
    rsx! {
        Link { to, class: "mfm-mention", aria_busy: pending().then_some("true"),
            onclick_only: true, onclick: move |event: MouseEvent| {
                event.stop_propagation();
                if *pending.peek() || state.account.peek().is_none() { return; }
                let origin = router.full_route_string();
                let viewer = *state.viewer_revision.peek();
                let handle = lookup_handle.clone();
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
            {mention_content(Some(&handle), label, logo, children)}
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
        div { class: "mfm", {render_nodes(&parsed.read().nodes, &images, None, None, None, &BTreeMap::new())} }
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
    mention_icons: &BTreeMap<String, String>,
) -> Element {
    rsx! { for (index, node) in nodes.iter().enumerate() {
        Fragment { key: "{index}", {render_node(node, images, remote, author, guest_urls, mention_icons)} }
    } }
}

fn render_node(
    node: &Node,
    images: &[String],
    remote: Option<&str>,
    author: Option<&str>,
    guest_urls: Option<&BTreeMap<String, String>>,
    mention_icons: &BTreeMap<String, String>,
) -> Element {
    match node {
        Node::UnicodeEmoji(text) => rsx! { Twemoji { emoji: text.clone() } },
        Node::Text(text) | Node::Plain(text) => rsx! { EmojiText { text: text.clone() } },
        Node::Newline => rsx! { br {} },
        Node::Bold(children) => {
            rsx! { strong { {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } }
        }
        Node::Italic(children) => rsx! { em { {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } },
        Node::Strike(children) => rsx! { del { {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } },
        Node::Small(children) => {
            rsx! { small { {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } }
        }
        Node::InlineCode(text) => rsx! { code { "{text}" } },
        Node::CodeBlock { code, language } => rsx! { pre { code {
            "data-language": language.as_deref().unwrap_or(""), "{code}"
        } } },
        Node::Quote(children) => {
            rsx! { blockquote { {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } }
        }
        Node::Center(children) => {
            rsx! { div { class: "mfm-center", {render_nodes(children, images, remote, author, guest_urls, mention_icons)} } }
        }
        Node::Mention(acct) => {
            let handle = mention_acct(acct, author, &local_domain());
            let guest_url = handle.as_ref().and_then(|handle| guest_urls?.get(handle)).cloned();
            let logo = mention_logo(handle.as_deref(), acct, mention_icons);
            rsx! { MentionLink { handle, guest_url, label: Some(acct.clone()), logo, "{acct}" } }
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
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_nodes(children, images, remote, author, guest_urls, mention_icons)}
        } },
        Node::Link { children, .. } => render_nodes(children, images, remote, author, guest_urls, mention_icons),
        Node::Function { effect, children } => rsx! { span {
            class: effect.class(), style: effect.style(),
            tabindex: if effect.name() == "blur" { Some(0) } else { None },
            {render_nodes(children, images, remote, author, guest_urls, mention_icons)}
        } },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_domain_gets_a_logo() {
        let icons = BTreeMap::from([("peer.example".to_string(), "/site-icons/peer.example".to_string())]);
        assert_eq!(
            mention_logo(Some("cat@peer.example"), "@cat@peer.example", &icons),
            Some(MentionLogo::Peer("/site-icons/peer.example".into()))
        );
        // A resolved local handle uses the bundled icon.
        assert_eq!(mention_logo(Some("friend"), "@friend", &icons), Some(MentionLogo::Local));
        // The peer's own domain is what the route is keyed by, not the author's.
        assert_eq!(
            mention_logo(Some("cat@peer.example"), "@cat@author.example", &icons),
            Some(MentionLogo::Peer("/site-icons/peer.example".into()))
        );
        // No cached icon, no request.
        assert_eq!(mention_logo(Some("dog@peer.example"), "@dog@peer.example", &icons), None);
        // An unresolved label with a stated domain still resolves a cached logo.
        assert_eq!(
            mention_logo(None, "@cat@peer.example", &icons),
            Some(MentionLogo::Peer("/site-icons/peer.example".into()))
        );
        // No domain at all: no invented domain, no logo.
        assert_eq!(mention_logo(None, "@unknown", &icons), None);
        assert_eq!(mention_logo(None, "", &icons), None);
    }

    #[test]
    fn rich_labels_keep_their_markup() {
        let children = vec![
            HtmlInline::Text("@cat".into()),
            HtmlInline::Emoji { name: "blob".into() },
        ];
        assert_eq!(plain_label(&children), None);
        assert_eq!(inline_label(&children), "@cat:blob:");
        assert_eq!(plain_label(&[HtmlInline::Text("@cat".into())]), Some("@cat".into()));
    }
}
