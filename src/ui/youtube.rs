//! The privacy-enhanced player loads near the viewport, without autoplay.

use super::i18n::Message;
use crate::youtube_url::youtube_video_id;
use dioxus::prelude::*;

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
            iframe {
                key: "{id}",
                class: "youtube-embed-frame",
                src: "{EMBED_BASE}{id}",
                title: Message::YoutubeEmbedTitle.text(),
                "loading": "lazy",
                allowfullscreen: true,
                referrerpolicy: "strict-origin-when-cross-origin",
            }
        }
    }
}
