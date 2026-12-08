//! SSR and live composer preview use the same Rust AST. Dioxus escapes text and
//! attributes; user input never enters `dangerous_inner_html`.
use crate::api;
use crate::models::{
    emoji::{is_emoji_name, EmojiOccurrence},
    mentions::{mention_parts, plain_label, MentionMedia},
    note_html::{mention_acct, HtmlBlock, HtmlBody, HtmlInline},
};
use crate::ui::{
    local_domain, profile_error_message, profile_link, AppState, EmojiText, Route, Twemoji,
};
use dioxus::prelude::*;
use nyatilake_mfm::{is_safe_url, layout_nodes, parse, Document, Node, STYLES};
use std::collections::BTreeMap;

mod inline_emoji;
use inline_emoji::InlineCustomEmoji;
pub(crate) use inline_emoji::{EmojiBubble, EmojiInfo};

#[derive(Clone, Copy, Default)]
struct RenderContext<'a> {
    images: &'a [String],
    remote: Option<&'a str>,
    author: Option<&'a str>,
    guest_urls: Option<&'a BTreeMap<String, String>>,
    mention_media: Option<&'a MentionMedia>,
    single_emoji: Option<&'a str>,
    inspect: bool,
    inert: bool,
}

impl RenderContext<'_> {
    fn inside_link(self) -> Self {
        Self {
            inert: true,
            ..self
        }
    }

    fn emoji(self, name: &str) -> Element {
        rsx! { InlineCustomEmoji {
            key: "{name}", name: name.to_owned(), remote_emoji_note_id: self.remote.map(str::to_owned),
            author_host: self.author.map(str::to_owned), doubled: self.single_emoji == Some(name),
            inspect: self.inspect, linked: self.inert,
        } }
    }
}

/// Whitespace is neutral; every substantive node must be the one emoji.
fn one_emoji<'a, T>(
    nodes: &'a [T],
    mut describe: impl FnMut(&'a T) -> Result<Option<&'a str>, ()>,
) -> Result<Option<&'a str>, ()> {
    let mut found = None;
    for node in nodes {
        let Some(name) = describe(node)? else {
            continue;
        };
        if found.replace(name).is_some() {
            return Err(());
        }
    }
    Ok(found)
}

fn single_mfm_emoji<'a>(document: &'a Document, allowed: &[String]) -> Option<&'a str> {
    fn scan(nodes: &[Node]) -> Result<Option<&str>, ()> {
        one_emoji(nodes, |node| match node {
            Node::Text(text) if text.trim().is_empty() => Ok(None),
            Node::Newline => Ok(None),
            Node::Bold(children) | Node::Italic(children) | Node::Strike(children) => {
                scan(children)
            }
            Node::CustomEmoji(name) => Ok(Some(name)),
            _ => Err(()),
        })
    }
    if document.limited {
        return None;
    }
    scan(&document.nodes).ok().flatten().filter(|name| {
        is_emoji_name(name) && allowed.iter().any(|allowed| allowed.as_str() == *name)
    })
}

fn single_html_emoji(body: &HtmlBody) -> Option<&str> {
    fn scan(nodes: &[HtmlInline]) -> Result<Option<&str>, ()> {
        one_emoji(nodes, |node| match node {
            HtmlInline::Text(text) | HtmlInline::Verbatim(text) if text.trim().is_empty() => {
                Ok(None)
            }
            HtmlInline::Break => Ok(None),
            HtmlInline::Bold(children)
            | HtmlInline::Italic(children)
            | HtmlInline::Strike(children) => scan(children),
            HtmlInline::Emoji { name } if is_emoji_name(name) => Ok(Some(name)),
            _ => Err(()),
        })
    }
    one_emoji(&body.blocks, |block| match block {
        HtmlBlock::Paragraph { children } => scan(children),
        _ => Err(()),
    })
    .ok()
    .flatten()
}

/// Mount once at the application root, not once for every note.
#[component]
pub fn MfmStyles() -> Element {
    let emoji_styles = include_str!("mfm_view/inline_emoji.css");
    rsx! { document::Style { "{STYLES}" } document::Style { "{emoji_styles}" } }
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
    #[props(default)] mention_media: MentionMedia,
) -> Element {
    let parsed = use_memo(use_reactive(&text, |value| parse(&value)));
    let context = RenderContext {
        images: &body_emojis,
        remote: remote_emoji_note_id.as_deref(),
        author: author_host.as_deref(),
        mention_media: Some(&mention_media),
        ..Default::default()
    };
    let document = parsed.read();
    render_document(&document, context)
}

/// Renders an already parsed document, so one parse can also feed link collection.
#[component]
pub fn MfmParsed(
    document: Document,
    #[props(default)] body_emojis: Vec<String>,
    remote_emoji_note_id: Option<String>,
    #[props(default)] author_host: Option<String>,
    #[props(default)] mfm_mention_urls: BTreeMap<String, String>,
    #[props(default)] mention_media: MentionMedia,
    #[props(default)] inspect_emojis: bool,
    #[props(default)] preview: bool,
) -> Element {
    let context = RenderContext {
        images: &body_emojis,
        remote: remote_emoji_note_id.as_deref(),
        author: author_host.as_deref(),
        guest_urls: Some(&mfm_mention_urls),
        mention_media: Some(&mention_media),
        single_emoji: single_mfm_emoji(&document, &body_emojis),
        inspect: inspect_emojis,
        inert: preview,
    };
    render_document(&document, context)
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

#[derive(Clone, Debug, PartialEq)]
struct MentionPresentation {
    parts: Option<(String, Option<String>, Option<String>)>,
    avatar: Option<String>,
    icon: Option<String>,
}

fn mention_presentation(
    handle: Option<String>,
    label: Option<&str>,
    media: Option<&MentionMedia>,
) -> (Option<String>, MentionPresentation) {
    let account = handle
        .as_ref()
        .and_then(|handle| media?.accounts.get(handle));
    let handle = match account {
        Some(account) => Some(account.handle.clone()),
        None => handle,
    };
    let parts = if let Some(account) = account {
        let (user, domain) = account
            .handle
            .split_once('@')
            .map_or((account.handle.as_str(), None), |(user, host)| {
                (user, Some(host))
            });
        let suffix = label
            .and_then(|label| label.trim().split_once(char::is_whitespace))
            .map(|(_, suffix)| suffix.trim())
            .filter(|suffix| !suffix.is_empty())
            .map(str::to_owned);
        Some((
            format!("@{user}"),
            domain.map(|host| format!("@{host}")),
            suffix,
        ))
    } else {
        label
            .filter(|label| !label.trim().is_empty())
            .map(|label| mention_parts(handle.as_deref(), label))
    };
    let icon = parts
        .as_ref()
        .and_then(|parts| parts.1.as_deref()?.strip_prefix('@'))
        .map(str::to_ascii_lowercase)
        .filter(|host| media.is_some_and(|media| media.site_icons.contains(host)))
        .map(|host| format!("/site-icons/{host}?local=true"));
    let avatar = account.and_then(|account| account.avatar_url.clone());
    (
        handle,
        MentionPresentation {
            parts,
            avatar,
            icon,
        },
    )
}

/// Typed projection of a remote HTML body. No original markup reaches the page,
/// so text escapes naturally and only permitted nodes render.
#[component]
pub fn HtmlBodyView(
    body: HtmlBody,
    remote_emoji_note_id: Option<String>,
    #[props(default)] mention_media: MentionMedia,
    #[props(default)] author_host: Option<String>,
    #[props(default)] inspect_emojis: bool,
    #[props(default)] preview: bool,
) -> Element {
    let context = RenderContext {
        remote: remote_emoji_note_id.as_deref(),
        author: author_host.as_deref(),
        mention_media: Some(&mention_media),
        single_emoji: single_html_emoji(&body),
        inspect: inspect_emojis,
        inert: preview,
        ..Default::default()
    };
    rsx! { div { class: "mfm html-body", {render_blocks(&body.blocks, context)} } }
}

fn render_blocks(blocks: &[HtmlBlock], context: RenderContext<'_>) -> Element {
    rsx! { for (index, block) in blocks.iter().enumerate() {
        Fragment { key: "{index}", {render_block(block, context)} }
    } }
}

fn render_block(block: &HtmlBlock, context: RenderContext<'_>) -> Element {
    match block {
        HtmlBlock::Paragraph { children } => rsx! { p { {render_inlines(children, context)} } },
        HtmlBlock::Quote { children } => rsx! { blockquote { {render_blocks(children, context)} } },
        HtmlBlock::List { ordered, items } => {
            let rows = rsx! { for (index, item) in items.iter().enumerate() {
                li { key: "{index}", {render_blocks(item, context)} }
            } };
            if *ordered {
                rsx! { ol { {rows} } }
            } else {
                rsx! { ul { {rows} } }
            }
        }
        HtmlBlock::Code { text } => rsx! { pre { code { "{text}" } } },
        HtmlBlock::Source { .. } if context.inert => rsx! {},
        HtmlBlock::Source { url } => rsx! { p { class: "note-source-link", a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", "{url}"
        } } },
    }
}

fn render_inlines(children: &[HtmlInline], context: RenderContext<'_>) -> Element {
    rsx! { for (index, child) in children.iter().enumerate() {
        Fragment { key: "{index}", {render_inline(child, context)} }
    } }
}

fn render_inline(node: &HtmlInline, context: RenderContext<'_>) -> Element {
    match node {
        HtmlInline::Text(text) | HtmlInline::Verbatim(text) => {
            rsx! { EmojiText { text: text.clone() } }
        }
        HtmlInline::Break => rsx! { br {} },
        HtmlInline::Bold(children) => rsx! { strong { {render_inlines(children, context)} } },
        HtmlInline::Italic(children) => rsx! { em { {render_inlines(children, context)} } },
        HtmlInline::Strike(children) => rsx! { del { {render_inlines(children, context)} } },
        HtmlInline::Code(text) => rsx! { code { "{text}" } },
        HtmlInline::Emoji { name } => context.emoji(name),
        HtmlInline::Link { children, .. } | HtmlInline::Mention { children, .. }
            if context.inert =>
        {
            render_inlines(children, context)
        }
        HtmlInline::Link { url, children } => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_inlines(children, context.inside_link())}
        } },
        HtmlInline::Mention {
            acct,
            external_url,
            children,
        } => {
            let (handle, presentation) = mention_presentation(
                acct.clone(),
                plain_label(children).as_deref(),
                context.mention_media,
            );
            rsx! {
                MentionLink { handle, guest_url: external_url.clone(),
                    presentation, {render_inlines(children, context.inside_link())}
                }
            }
        }
    }
}

#[component]
fn MentionLink(
    handle: Option<String>,
    guest_url: Option<String>,
    presentation: MentionPresentation,
    children: Element,
) -> Element {
    let signed_in =
        try_consume_context::<AppState>().is_some_and(|state| state.account.read().is_some());
    if let Some(url) = guest_url.filter(|_| !signed_in) {
        return rsx! { a {
            href: url, target: "_blank", rel: "nofollow noopener noreferrer",
            class: "mfm-mention", {mention_content(presentation, children)}
        } };
    }
    let Some(handle) = handle else {
        return rsx! { span { class: "mfm-mention",
            {mention_content(presentation, children)}
        } };
    };
    if signed_in && handle.contains('@') {
        return rsx! { RemoteMentionLink { key: "{handle}", handle, presentation, {children} } };
    }
    rsx! { Link { to: profile_link(handle), class: "mfm-mention",
        {mention_content(presentation, children)}
    } }
}

fn mention_content(presentation: MentionPresentation, children: Element) -> Element {
    let MentionPresentation {
        parts,
        avatar,
        icon,
    } = presentation;
    rsx! {
        if let Some((name, domain, suffix)) = parts {
            span { class: "mfm-mention-name",
                if let Some(user) = name.strip_prefix('@') {
                    "@"
                    if let Some(src) = avatar {
                        MentionImage { class: "mfm-mention-avatar", src }
                    }
                    "{user}"
                } else {
                    "{name}"
                }
            }
            if let Some(domain) = domain {
                span { class: "mfm-mention-domain",
                    "@"
                    if let Some(src) = icon {
                        MentionImage { class: "mfm-mention-icon", src }
                    }
                    {domain.trim_start_matches('@')}
                }
            }
            if let Some(suffix) = suffix {
                span { class: "mfm-mention-suffix", " {suffix}" }
            }
        } else {
            {children}
        }
    }
}

#[component]
fn MentionImage(class: &'static str, src: String) -> Element {
    let mut failed = use_signal(|| None::<String>);
    rsx! {
        if failed.read().as_deref() != Some(src.as_str()) {
            img { class, src: src.clone(), alt: "", aria_hidden: "true",
                loading: "lazy", decoding: "async", referrerpolicy: "no-referrer",
                onerror: move |_| failed.set(Some(src.clone()))
            }
        }
    }
}

#[component]
fn RemoteMentionLink(
    handle: String,
    presentation: MentionPresentation,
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
                    let result = api::profile::open_mentioned_profile(handle).await;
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
            {mention_content(presentation, children)}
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
        crate::api::emojis::emoji_matches(request)
            .await
            .unwrap_or_default()
    });
    let images = matches().unwrap_or_default();
    let document = parsed.read();
    let context = RenderContext {
        images: &images,
        single_emoji: single_mfm_emoji(&document, &images),
        ..Default::default()
    };
    render_document(&document, context)
}

#[component]
pub fn ExcerptWithEmojis(
    text: String,
    emojis: Vec<EmojiOccurrence>,
    remote_emoji_note_id: Option<String>,
    #[props(default)] inspect_emojis: bool,
    #[props(default)] author_host: Option<String>,
) -> Element {
    let context = RenderContext {
        remote: remote_emoji_note_id.as_deref(),
        author: author_host.as_deref(),
        inspect: inspect_emojis,
        ..Default::default()
    };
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
        parts.push(rsx! { EmojiText { text: before } {context.emoji(&emoji.name)} });
        end = text.len() - suffix.len();
    }
    let tail = &text[end..];
    rsx! { {parts.into_iter()} EmojiText { text: tail.to_owned() } }
}

fn render_document(document: &Document, context: RenderContext<'_>) -> Element {
    rsx! { div { class: "mfm", {render_nodes(&document.nodes, context)} } }
}

fn render_nodes(nodes: &[Node], context: RenderContext<'_>) -> Element {
    render_flow(nodes, context, false)
}

fn render_flow(nodes: &[Node], context: RenderContext<'_>, quoted: bool) -> Element {
    rsx! { for (index, node) in layout_nodes(nodes, quoted).enumerate() {
        Fragment { key: "{index}", {render_node(node, context)} }
    } }
}

fn render_node(node: &Node, context: RenderContext<'_>) -> Element {
    match node {
        Node::UnicodeEmoji(text) => rsx! { Twemoji { emoji: text.clone() } },
        Node::Text(text) | Node::Plain(text) => rsx! { EmojiText { text: text.clone() } },
        Node::Newline => rsx! { br {} },
        Node::Bold(children) => rsx! { strong { {render_nodes(children, context)} } },
        Node::Italic(children) => rsx! { em { {render_nodes(children, context)} } },
        Node::Strike(children) => rsx! { del { {render_nodes(children, context)} } },
        Node::Small(children) => rsx! { small { {render_nodes(children, context)} } },
        Node::InlineCode(text) => rsx! { code { "{text}" } },
        Node::CodeBlock { code, language } => rsx! { pre { code {
            "data-language": language.as_deref().unwrap_or(""), "{code}"
        } } },
        Node::Quote(children) => rsx! { blockquote { {render_flow(children, context, true)} } },
        Node::Center(children) => {
            rsx! { div { class: "mfm-center", {render_nodes(children, context)} } }
        }
        Node::Mention(acct) if context.inert => rsx! { span { class: "mfm-mention", "{acct}" } },
        Node::Mention(acct) => {
            let handle = mention_acct(acct, context.author, &local_domain());
            let guest_url = handle
                .as_ref()
                .and_then(|handle| context.guest_urls?.get(handle))
                .cloned();
            let (handle, presentation) =
                mention_presentation(handle, Some(acct), context.mention_media);
            rsx! { MentionLink { handle, guest_url, presentation, "{acct}" } }
        }
        Node::Hashtag(tag) => rsx! { span { class: "mfm-hashtag", "#{tag}" } },
        Node::CustomEmoji(name) if context.images.iter().any(|image| image == name) => {
            context.emoji(name)
        }
        Node::CustomEmoji(name) => rsx! { span {
            class: "mfm-custom-emoji", title: "커스텀 이모지: {name}", ":{name}:"
        } },
        Node::Url(url) if !context.inert && is_safe_url(url) => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", "{url}"
        } },
        Node::Url(url) => rsx! { "{url}" },
        Node::Link { url, children, .. } if !context.inert && is_safe_url(url) => rsx! { a {
            href: "{url}", target: "_blank", rel: "nofollow noopener noreferrer", {render_nodes(children, context.inside_link())}
        } },
        Node::Link { children, .. } => render_nodes(children, context),
        Node::Function { effect, children } if effect.name() == "sparkle" => rsx! { span {
            class: effect.class(),
            span { class: "mfm-sparkle-content", {render_nodes(children, context)} }
            span { class: "mfm-sparkle-particles", aria_hidden: "true",
                span {} span {} span {}
            }
        } },
        Node::Function { effect, children } => rsx! { span {
            class: effect.class(), style: effect.style(),
            tabindex: if !context.inert && effect.name() == "blur" { Some(0) } else { None },
            {render_nodes(children, context)}
        } },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "server")]
    #[test]
    fn sparkle_art_ssr_keeps_links_rows_and_decorations_separate() {
        let document = parse(include_str!(
            "../crates/nyatilake-mfm/fixtures/sparkle-art.mfm"
        ));
        let html = dioxus::ssr::render_element(rsx! { MfmParsed {
            document, remote_emoji_note_id: None,
        } });
        let fragment = scraper::Html::parse_fragment(&html);
        let select = |css| scraper::Selector::parse(css).unwrap();
        let link = fragment
            .select(&select(".mfm-sparkle a"))
            .next()
            .expect("sparkle must not replace its child link");
        assert_eq!(link.value().attr("href"), Some("https://example.org/"));
        assert_eq!(link.text().collect::<String>(), "Sparkle link");

        assert_eq!(
            fragment.select(&select(".mfm-sparkle-content br")).count(),
            2
        );
        assert!(fragment
            .select(&select(".mfm-center + br"))
            .next()
            .is_none());
        assert_eq!(
            fragment
                .select(&select(".mfm-sparkle [aria-hidden='true']"))
                .count(),
            3
        );
    }

    #[cfg(feature = "server")]
    #[test]
    fn nested_quote_ssr_keeps_only_authored_blank_rows() {
        let select = scraper::Selector::parse(".mfm > blockquote").unwrap();
        for (source, blanks) in [
            ("> > 인용\n> 야호", 0),
            ("> > 인용\n> \n> 야호", 1),
            ("> > 인용\n> \n> \n> 야호", 2),
        ] {
            let html = dioxus::ssr::render_element(rsx! { MfmParsed {
                document: parse(source), remote_emoji_note_id: None,
            } });
            let fragment = scraper::Html::parse_fragment(&html);
            let outer = fragment.select(&select).next().unwrap();
            let mut children = outer.child_elements();
            let inner = children.next().unwrap();
            assert_eq!(inner.value().name(), "blockquote");
            assert_eq!(inner.text().collect::<String>(), "인용");
            assert_eq!(
                children
                    .map(|child| child.value().name())
                    .collect::<Vec<_>>(),
                vec!["br"; blanks]
            );
            assert_eq!(outer.text().collect::<String>(), "인용야호");
        }
    }

    #[cfg(feature = "server")]
    #[test]
    fn cross_line_geometry_ssr_keeps_one_frame_in_notes_and_previews() {
        for preview in [false, true] {
            let document = parse(include_str!(
                "../crates/nyatilake-mfm/fixtures/position-art.mfm"
            ));
            let html = dioxus::ssr::render_element(rsx! { MfmParsed {
                document, body_emojis: vec!["tile".to_owned()],
                remote_emoji_note_id: Some("fixture".to_owned()), author_host: Some("example.org".to_owned()),
                preview, inspect_emojis: !preview,
            } });
            let fragment = scraper::Html::parse_fragment(&html);
            let select = |css| scraper::Selector::parse(css).unwrap();
            let group = fragment
                .select(&select(".mfm > .mfm-geometry"))
                .next()
                .unwrap();
            assert_eq!(group.select(&select(":scope > br")).count(), 2);
            assert_eq!(
                group
                    .select(&select(
                        ".mfm-geometry[style='transform:rotate(-405deg);'] img.unicode-emoji"
                    ))
                    .count(),
                1
            );
            assert_eq!(
                group
                    .select(&select(
                        ".mfm-geometry[style='transform:scale(1,-1);'] img.inline-custom-emoji"
                    ))
                    .next()
                    .unwrap()
                    .value()
                    .attr("src"),
                Some("/remote-note-emoji-icons/fixture/tile")
            );
            assert!(!html.contains("$["));
        }
    }

    #[test]
    fn only_a_solo_resolved_mfm_emoji_gets_lone_sizing() {
        let allowed = vec!["blob".to_owned()];
        assert_eq!(
            single_mfm_emoji(&parse(" \n:blob:\t "), &allowed),
            Some("blob")
        );
        assert_eq!(
            single_mfm_emoji(&parse("**:blob:**"), &allowed),
            Some("blob")
        );
        for text in [
            ":ghost:",
            ":blob: :blob:",
            "hi :blob:",
            "😀",
            "`:blob:`",
            "<plain>:blob:</plain>",
            "[:blob:](https://example.org)",
        ] {
            assert_eq!(single_mfm_emoji(&parse(text), &allowed), None, "{text}");
        }
    }

    #[test]
    fn typed_html_counts_only_the_emoji_and_whitespace_as_one_item() {
        let emoji = HtmlInline::Emoji {
            name: "blob".into(),
        };
        let body = |children| HtmlBody {
            blocks: vec![HtmlBlock::Paragraph { children }],
        };
        assert_eq!(
            single_html_emoji(&body(vec![
                HtmlInline::Text(" ".into()),
                emoji.clone(),
                HtmlInline::Break
            ])),
            Some("blob")
        );
        assert_eq!(
            single_html_emoji(&body(vec![HtmlInline::Code(":blob:".into())])),
            None
        );
        assert_eq!(
            single_html_emoji(&body(vec![HtmlInline::Text(":blob:".into())])),
            None
        );
        assert_eq!(
            single_html_emoji(&body(vec![HtmlInline::Link {
                url: "https://example.org".into(),
                children: vec![emoji]
            }])),
            None
        );
    }

    #[test]
    fn mention_media_uses_the_resolved_account_and_its_own_domain() {
        let media = MentionMedia {
            accounts: BTreeMap::from([(
                "label@author.example".into(),
                crate::models::mentions::MentionAccount {
                    handle: "Seen@peer.example".into(),
                    avatar_url: Some("/profile-media/1/avatar?local=true".into()),
                },
            )]),
            site_icons: ["peer.example".into(), "author.example".into()].into(),
        };
        let (route, badge) = mention_presentation(
            Some("label@author.example".into()),
            Some("@label@author.example (bot)"),
            Some(&media),
        );

        assert_eq!(route.as_deref(), Some("Seen@peer.example"));
        assert_eq!(
            badge.parts,
            Some((
                "@Seen".into(),
                Some("@peer.example".into()),
                Some("(bot)".into())
            ))
        );
        assert_eq!(
            badge.avatar.as_deref(),
            Some("/profile-media/1/avatar?local=true")
        );
        assert_eq!(
            badge.icon.as_deref(),
            Some("/site-icons/peer.example?local=true")
        );
    }

    #[test]
    fn unresolved_or_avatarless_mentions_keep_their_text_without_a_fake_avatar() {
        let media = MentionMedia {
            accounts: BTreeMap::from([(
                "friend".into(),
                crate::models::mentions::MentionAccount {
                    handle: "friend".into(),
                    avatar_url: None,
                },
            )]),
            ..Default::default()
        };
        for name in ["friend", "unknown"] {
            let label = format!("@{name}");
            let (_, badge) = mention_presentation(Some(name.into()), Some(&label), Some(&media));
            assert_eq!(badge.parts, Some((format!("@{name}"), None, None)));
            assert_eq!((badge.avatar, badge.icon), (None, None));
        }
        // Rich source children remain the fallback if the actor cannot be resolved.
        let (_, badge) = mention_presentation(None, None, Some(&media));
        assert_eq!(badge.parts, None);
    }
}
