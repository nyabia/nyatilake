//! Click-to-load YouTube embeds for note bodies.
//!
//! Body links to canonical YouTube URLs get an embed block below the body.
//! Nothing is fetched from YouTube before an explicit click; afterwards the
//! video loads from the privacy-enhanced `youtube-nocookie.com` player
//! without autoplay. Body links themselves stay untouched.
//! See `docs/architecture.md#federation-safety`.

use super::i18n::Message;
use dioxus::prelude::*;
use lucide_dioxus::Play;

/// Privacy-enhanced embed host required for consent-lite playback.
const EMBED_BASE: &str = "https://www.youtube-nocookie.com/embed/";
/// YouTube video ids are exactly eleven ASCII `[A-Za-z0-9_-]` characters.
const VIDEO_ID_LEN: usize = 11;
/// Exact first-party hosts accepted in body links (no arbitrary subdomains).
const VIDEO_HOSTS: [&str; 4] = [
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
];

/// Extracts an embeddable video id from one body link URL.
///
/// Only `https` URLs on the exact known hosts, without credentials or a
/// non-default port (`Url` normalizes an explicit `:443` away), and only the
/// canonical shapes `watch?v=ID`, `youtu.be/ID`, `/shorts/ID` and `/live/ID`
/// are accepted. Query and fragment parts are dropped because only the
/// video id is embedded.
pub(crate) fn youtube_video_id(raw: &str) -> Option<String> {
    let link = url::Url::parse(raw).ok()?;
    if link.scheme() != "https"
        || link.port().is_some()
        || !link.username().is_empty()
        || link.password().is_some()
    {
        return None;
    }
    let host = link.host_str()?;
    let mut segments = link.path_segments()?;
    let first = segments.next()?;
    if host == "youtu.be" {
        return segments
            .next()
            .is_none()
            .then(|| checked_id(first))
            .flatten();
    }
    if !VIDEO_HOSTS.contains(&host) {
        return None;
    }
    if first == "watch" {
        if segments.next().is_some() {
            return None;
        }
        let mut pairs = link.query_pairs().filter(|(key, _)| key == "v");
        let (_, value) = pairs.next()?;
        // A second `v` parameter makes the URL ambiguous; drop it.
        return pairs.next().is_none().then(|| checked_id(&value)).flatten();
    }
    if matches!(first, "shorts" | "live") {
        let id = segments.next()?;
        return segments
            .next()
            .is_none()
            .then_some(checked_id(id))
            .flatten();
    }
    None
}

fn checked_id(candidate: &str) -> Option<String> {
    (candidate.len() == VIDEO_ID_LEN
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'))
    .then(|| candidate.to_owned())
}

#[component]
pub(super) fn YoutubeEmbeds(urls: Vec<String>) -> Element {
    // Body links are few; an order-preserving scan beats hashing plus cloning.
    let mut ids: Vec<String> = Vec::new();
    for url in &urls {
        if let Some(id) = youtube_video_id(url) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    rsx! {
        for id in ids {
            YoutubeEmbed { key: "{id}", video_id: id }
        }
    }
}

#[component]
fn YoutubeEmbed(video_id: String) -> Element {
    let mut loaded = use_signal(|| false);
    let src = format!("{EMBED_BASE}{video_id}");
    let hint = Message::YoutubeEmbedLoadHint.text();
    rsx! {
        div { class: "youtube-embed",
            if loaded() {
                // `allowfullscreen` keeps the player's fullscreen control,
                // the referrer policy is YouTube's recommended cross-origin
                // setting for embeds.
                iframe {
                    class: "youtube-embed-frame",
                    src,
                    title: Message::YoutubeEmbedTitle.text(),
                    allowfullscreen: true,
                    referrerpolicy: "strict-origin-when-cross-origin",
                }
            } else {
                button {
                    class: "youtube-embed-cover",
                    r#type: "button",
                    aria_label: Message::YoutubeEmbedPlay.text(),
                    title: hint.clone(),
                    onclick: move |_| loaded.set(true),
                    span { class: "youtube-embed-play", Play { size: 26 } }
                    span { class: "youtube-embed-hint", "{hint}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::youtube_video_id;

    fn id(url: &str) -> Option<String> {
        youtube_video_id(url).inspect(|found| {
            assert_eq!(found.len(), 11);
            assert!(found
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        })
        .map(|found| found.to_owned())
    }

    #[test]
    fn accepts_canonical_watch_and_short_link_forms() {
        let expected = Some("dQw4w9WgXcQ".to_owned());
        assert_eq!(id("https://www.youtube.com/watch?v=dQw4w9WgXcQ"), expected);
        assert_eq!(id("https://youtube.com/watch?v=dQw4w9WgXcQ"), expected);
        assert_eq!(
            id("https://m.youtube.com/watch?v=dQw4w9WgXcQ&t=42s"),
            expected
        );
        assert_eq!(id("https://youtu.be/dQw4w9WgXcQ"), expected);
        assert_eq!(id("https://youtu.be/dQw4w9WgXcQ?si=xQ-9&t=1"), expected);
        assert_eq!(id("https://www.youtube.com/shorts/dQw4w9WgXcQ"), expected);
        assert_eq!(id("https://www.youtube.com/live/dQw4w9WgXcQ"), expected);
        // Host case is normalized by the URL parser; fragments are dropped.
        assert_eq!(id("https://WWW.YouTube.be/x"), None); // host not first-party
        assert_eq!(
            id("https://WWW.YOUTUBE.COM/watch?v=dQw4w9WgXcQ#frag"),
            expected
        );
        assert_eq!(
            id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLrEnAwr24Q8"),
            expected
        );
        assert_eq!(
            id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t"),
            expected
        ); // extra params dropped
        assert_eq!(
            id("https://youtu.be/dQw4w9WgXcR?feature=shared"),
            Some("dQw4w9WgXcR".into())
        );
    }

    #[test]
    fn rejects_lookalike_and_nonstandard_urls() {
        assert_eq!(id("https://youtube.com.evil.net/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(
            id("https://evil.example/?u=https://youtu.be/dQw4w9WgXcQ"),
            None
        );
        assert_eq!(id("https://notyoutube.com/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(id("https://www.youtube.com/watch?video=dQw4w9WgXcQ"), None);
        assert_eq!(id("https://www.youtube.com/watch"), None); // missing v
    }

    #[test]
    fn rejects_bad_ids_and_transports() {
        assert_eq!(id("https://youtu.be/dQw4w9WgXc"), None); // 10 chars
        assert_eq!(id("https://youtu.be/dQw4w9WgXcQa"), None); // 12 chars
        assert_eq!(id("https://youtu.be/dQw4w9WgX."), None); // dot
        assert_eq!(id("https://youtu.be/동영상아이디12"), None); // non-ascii
        assert_eq!(id("http://www.youtube.com/watch?v=dQw4w9WgXcQ"), None); // not https
        assert_eq!(id("youtube://watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(id("https://www.youtube.com:8443/watch?v=dQw4w9WgXcQ"), None); // explicit port
        assert_eq!(id("https://user@www.youtube.com/watch?v=dQw4w9WgXcQ"), None); // credentials
        assert_eq!(
            id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&v=x123456789A"),
            None
        ); // double v
        assert_eq!(id("https://www.youtube.com/shorts/dQw4w9WgXcQ/extra"), None);
        assert_eq!(id("https://youtu.be/"), None);
        assert_eq!(id("not a url"), None);
    }
}
