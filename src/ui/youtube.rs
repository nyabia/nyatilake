//! Click-to-load YouTube embeds for note bodies.
//!
//! Body links to canonical YouTube URLs get an embed block below the body.
//! Nothing is fetched from YouTube before an explicit click; afterwards the
//! video loads from the privacy-enhanced `youtube-nocookie.com` player
//! without autoplay. Body links themselves stay untouched.
//! See `docs/architecture.md#federation-safety`.

use super::i18n::Message;
use crate::youtube_url::youtube_video_id;
use dioxus::prelude::*;
use lucide_dioxus::Play;

/// Privacy-enhanced embed host required for consent-lite playback.
const EMBED_BASE: &str = "https://www.youtube-nocookie.com/embed/";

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

