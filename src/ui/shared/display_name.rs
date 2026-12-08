//! Display names stay plain text with one exception: a `:shortcode:` the
//! server accepted for this account. Dioxus escapes every part, so a name is
//! never HTML, and a missing or broken icon falls back to the shortcode text.
use super::EmojiText;
use crate::models::{
    account::{Account, NameEmoji},
    emoji::visit_emoji_shortcodes,
};
use dioxus::prelude::*;

#[component]
pub(in crate::ui) fn DisplayName(account: Account) -> Element {
    let Account {
        display_name: name,
        name_emojis,
        ..
    } = account;
    rsx! { DisplayNameText { name, name_emojis } }
}

#[component]
pub(super) fn DisplayNameText(name: String, name_emojis: Vec<NameEmoji>) -> Element {
    if name_emojis.is_empty() || !name.contains(':') {
        return rsx! { EmojiText { text: name } };
    }
    let mut parts = Vec::new();
    let mut rendered = 0;
    visit_emoji_shortcodes(&name, |start, code| {
        let end = start + code.len() + 2;
        let Some(emoji) = name_emojis.iter().find(|emoji| emoji.name == code) else {
            return;
        };
        if start < rendered || !name.is_char_boundary(end) {
            return;
        }
        let before = name[rendered..start].to_owned();
        parts.push(rsx! { EmojiText { text: before } NameEmojiImage { emoji: emoji.clone() } });
        rendered = end;
    });
    let rest = &name[rendered..];
    parts.push(rsx! { EmojiText { text: rest.to_owned() } });
    rsx! { {parts.into_iter()} }
}

#[component]
fn NameEmojiImage(emoji: NameEmoji) -> Element {
    let shortcode = format!(":{}:", emoji.name);
    // A remembered address rather than a flag, so a replaced icon is tried
    // again instead of sticking at the plain shortcode.
    let mut broken = use_signal(|| None::<String>);
    let failed = broken.cloned();
    if failed.as_deref() == Some(emoji.url.as_str()) {
        return rsx! { span { class: "mfm-custom-emoji", "{shortcode}" } };
    }
    let onerror = {
        let url = emoji.url.clone();
        move |_| broken.set(Some(url.clone()))
    };
    rsx! {
        crate::mfm_view::EmojiBubble { label: shortcode.clone(), linked: true,
            glyph: rsx! { img { src: emoji.url.clone(), alt: "", loading: "lazy", referrerpolicy: "no-referrer" } },
            img { class: "inline-custom-emoji", src: emoji.url, alt: "{shortcode}",
                loading: "lazy", decoding: "async", referrerpolicy: "no-referrer", onerror }
        }
    }
}
