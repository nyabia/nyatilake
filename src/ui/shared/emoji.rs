//! Shared Unicode emoji presentation: self-hosted Twemoji images with a
//! native-text fallback, and the picker's searchable Unicode catalog.
//! Emoji are always rendered as escaped text or image attributes; no HTML
//! string is injected.

use crate::ui::i18n::Message;
use dioxus::prelude::*;
use std::sync::LazyLock;
use unicode_segmentation::UnicodeSegmentation;

const TWEMOJI: Asset = asset!("/assets/twemoji", AssetOptions::folder());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum EmojiGroup {
    Smileys,
    People,
    Animals,
    Food,
    Travel,
    Activities,
    Objects,
    Symbols,
    Flags,
}

impl EmojiGroup {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Smileys & Emotion" => Self::Smileys,
            "People & Body" => Self::People,
            "Animals & Nature" => Self::Animals,
            "Food & Drink" => Self::Food,
            "Travel & Places" => Self::Travel,
            "Activities" => Self::Activities,
            "Objects" => Self::Objects,
            "Symbols" => Self::Symbols,
            "Flags" => Self::Flags,
            _ => return None,
        })
    }

    pub(in crate::ui) fn label(self) -> String {
        match self {
            Self::Smileys => Message::EmojiGroupSmileys,
            Self::People => Message::EmojiGroupPeople,
            Self::Animals => Message::EmojiGroupAnimals,
            Self::Food => Message::EmojiGroupFood,
            Self::Travel => Message::EmojiGroupTravel,
            Self::Activities => Message::EmojiGroupActivities,
            Self::Objects => Message::EmojiGroupObjects,
            Self::Symbols => Message::EmojiGroupSymbols,
            Self::Flags => Message::EmojiGroupFlags,
        }
        .text()
    }

    const ALL: [Self; 9] = [
        Self::Smileys,
        Self::People,
        Self::Animals,
        Self::Food,
        Self::Travel,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
    ];
}

pub(in crate::ui) struct UnicodeEmoji {
    pub emoji: String,
    pub group: EmojiGroup,
    pub name: String,
    pub keywords: String,
}

impl UnicodeEmoji {
    pub(in crate::ui) fn annotations(&self) -> &str {
        let category = match self.group {
            EmojiGroup::Smileys => " smileys & emotion",
            EmojiGroup::People => " people & body",
            EmojiGroup::Animals => " animals & nature",
            EmojiGroup::Food => " food & drink",
            EmojiGroup::Travel => " travel & places",
            EmojiGroup::Activities => " activities",
            EmojiGroup::Objects => " objects",
            EmojiGroup::Symbols => " symbols",
            EmojiGroup::Flags => " flags",
        };
        self.keywords
            .strip_suffix(category)
            .unwrap_or(&self.keywords)
    }
}

#[derive(serde::Deserialize)]
struct RawEmoji {
    e: String,
    g: String,
    n: String,
    k: String,
}

static UNICODE_EMOJIS: LazyLock<Vec<UnicodeEmoji>> = LazyLock::new(|| {
    let raw: Vec<RawEmoji> = serde_json::from_str(include_str!("emoji_data.json"))
        .expect("valid generated emoji catalog");
    raw.into_iter()
        .filter_map(|entry| {
            Some(UnicodeEmoji {
                emoji: entry.e,
                group: EmojiGroup::from_name(&entry.g)?,
                name: entry.n,
                keywords: entry.k,
            })
        })
        .collect()
});

pub(in crate::ui) fn unicode_catalog() -> &'static [UnicodeEmoji] {
    &UNICODE_EMOJIS
}

/// Unicode emoji matching the picker's free-text query. The empty query keeps
/// the generated group order; otherwise names, keywords and the character
/// itself are searched case-insensitively.
pub(in crate::ui) fn unicode_matches(query: &str) -> Vec<&'static UnicodeEmoji> {
    let query = query.trim().trim_matches(':').trim().to_lowercase();
    if query.is_empty() {
        return UNICODE_EMOJIS.iter().collect();
    }
    // `keywords` is the lowercased annotation and English test name joined by
    // spaces, so a substring test searches names and aliases in one pass.
    UNICODE_EMOJIS
        .iter()
        .filter(|entry| entry.emoji == query || entry.keywords.contains(&query))
        .collect()
}

pub(in crate::ui) fn grouped_unicode(
    entries: Vec<&'static UnicodeEmoji>,
) -> Vec<(EmojiGroup, Vec<&'static UnicodeEmoji>)> {
    let mut buckets: [Vec<&'static UnicodeEmoji>; 9] = Default::default();
    for entry in entries {
        buckets[match entry.group {
            EmojiGroup::Smileys => 0,
            EmojiGroup::People => 1,
            EmojiGroup::Animals => 2,
            EmojiGroup::Food => 3,
            EmojiGroup::Travel => 4,
            EmojiGroup::Activities => 5,
            EmojiGroup::Objects => 6,
            EmojiGroup::Symbols => 7,
            EmojiGroup::Flags => 8,
        }]
        .push(entry);
    }
    EmojiGroup::ALL
        .into_iter()
        .zip(buckets)
        .filter_map(|(group, members)| (!members.is_empty()).then_some((group, members)))
        .collect()
}

/// Twemoji's file naming rule: keep U+FE0F in sequences that contain a ZWJ,
/// otherwise remove variation selectors. Lowercase hexadecimal code points are
/// joined by hyphens, e.g. `2764.svg`, `1f3f3-fe0f-200d-1f308.svg`,
/// `1f1f0-1f1f7.svg`, and `31-20e3.svg`.
pub(in crate::ui) fn twemoji_filename(emoji: &str) -> Option<String> {
    if !nyatilake_mfm::is_display_emoji(emoji) {
        return None;
    }
    let keep_variation = emoji.contains('\u{200d}');
    let mut filename = String::with_capacity(emoji.len() * 4 + 4);
    for ch in emoji.chars() {
        if !keep_variation && ch == '\u{fe0f}' {
            continue;
        }
        if !filename.is_empty() {
            filename.push('-');
        }
        use std::fmt::Write as _;
        let _ = write!(filename, "{:x}", ch as u32);
    }
    filename.push_str(".svg");
    Some(filename)
}

pub(in crate::ui) fn twemoji_src(emoji: &str) -> Option<String> {
    twemoji_filename(emoji).map(|filename| format!("{TWEMOJI}/{filename}"))
}

/// One Unicode emoji as a Twemoji image. The alt text is the original
/// character, so assistive technology and a failed image load both keep the
/// emoji readable as plain text.
#[component]
pub(crate) fn Twemoji(emoji: String, #[props(default)] no_title: bool) -> Element {
    let mut failed = use_signal(|| None::<String>);
    let Some(src) = twemoji_src(&emoji).filter(|src| failed.read().as_ref() != Some(src)) else {
        return rsx! { span { class: "unicode-emoji", "{emoji}" } };
    };
    rsx! {
        img { class: "unicode-emoji", src: src.clone(), alt: "{emoji}", title: (!no_title).then_some(emoji.as_str()),
            loading: "lazy", decoding: "async", draggable: "false",
            onmounted: move |event| {
                if let Some(src) = super::failed_image_src(event) { failed.set(Some(src)); }
            },
            onerror: move |_| failed.set(Some(src.clone()))
        }
    }
}

/// Plain text with each display emoji grapheme replaced by a Twemoji image.
/// Everything else remains escaped text; no markup is interpreted.
/// Splits plain text into maximal runs: `(false, run)` is ordinary text,
/// `(true, grapheme)` is one display emoji. Adjacent plain graphemes stay a
/// single run so an emoji-free string is one text node.
fn emoji_segments(text: &str) -> Vec<(bool, &str)> {
    let mut segments = Vec::new();
    let mut plain_start = 0;
    for (start, grapheme) in text.grapheme_indices(true) {
        if !nyatilake_mfm::is_display_emoji(grapheme) {
            continue;
        }
        if plain_start < start {
            segments.push((false, &text[plain_start..start]));
        }
        segments.push((true, grapheme));
        plain_start = start + grapheme.len();
    }
    if segments.is_empty() {
        segments.push((false, text));
    } else if plain_start < text.len() {
        segments.push((false, &text[plain_start..]));
    }
    segments
}

#[component]
pub(crate) fn EmojiText(text: String) -> Element {
    let segments = emoji_segments(&text);
    if segments.len() == 1 && !segments[0].0 {
        return rsx! { "{text}" };
    }
    rsx! {
        for (index, (emoji, run)) in segments.into_iter().enumerate() {
            if emoji {
                Twemoji { key: "{index}", emoji: run.to_owned() }
            } else {
                Fragment { key: "{index}", "{run}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twemoji_names_cover_sequences_and_variation_selectors() {
        assert_eq!(twemoji_filename("🦜").as_deref(), Some("1f99c.svg"));
        assert_eq!(twemoji_filename("❤️").as_deref(), Some("2764.svg"));
        assert_eq!(
            twemoji_filename("👩🏽‍💻").as_deref(),
            Some("1f469-1f3fd-200d-1f4bb.svg")
        );
        assert_eq!(
            twemoji_filename("🏳️‍🌈").as_deref(),
            Some("1f3f3-fe0f-200d-1f308.svg")
        );
        assert_eq!(twemoji_filename("🇰🇷").as_deref(), Some("1f1f0-1f1f7.svg"));
        assert_eq!(twemoji_filename("1️⃣").as_deref(), Some("31-20e3.svg"));
        assert_eq!(twemoji_filename("☝").as_deref(), None);
    }

    #[test]
    fn catalog_search_matches_names_keywords_and_characters() {
        assert!(unicode_matches("grinning").iter().any(|e| e.emoji == "😀"));
        assert!(unicode_matches("활짝").iter().any(|e| e.emoji == "😀"));
        assert!(unicode_matches("😀").iter().any(|e| e.emoji == "😀"));
        assert!(unicode_matches("south korea")
            .iter()
            .any(|e| e.emoji == "🇰🇷"));
        assert!(unicode_matches(":heart:").iter().any(|e| e.emoji == "❤️"));
        // Every catalog entry points at a generated Twemoji file name.
        for entry in unicode_matches("") {
            assert!(twemoji_filename(&entry.emoji).is_some(), "{}", entry.emoji);
        }
    }

    #[test]
    fn plain_text_is_one_run_and_emoji_are_separate() {
        assert_eq!(emoji_segments("plain words"), [(false, "plain words")]);
        assert_eq!(
            emoji_segments("hi 🦜 there"),
            [(false, "hi "), (true, "🦜"), (false, " there")]
        );
        assert_eq!(emoji_segments("🦜"), [(true, "🦜")]);
    }
}
