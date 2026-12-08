use super::{Account, AvatarSubject, EmojiOccurrence, Note, Visibility};
use crate::models::{account::NameEmoji, emoji::is_emoji_name};
use serde::{Deserialize, Serialize};

pub(crate) const REPLY_EXCERPT_CHARS: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyParentSummary {
    pub id: String,
    pub public_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub name_emojis: Vec<NameEmoji>,
    pub handle: String,
    pub avatar: AvatarSubject,
    pub created_at: String,
    pub visibility: Visibility,
    pub body: ReplyParentBody,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excerpt_emojis: Vec<EmojiOccurrence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyParentBody {
    Warning(String),
    Text(String),
}

impl ReplyParentBody {
    pub(crate) fn warning(source: &str) -> Self {
        Self::Warning(prefix(source, REPLY_EXCERPT_CHARS).to_owned())
    }

    pub(crate) fn plain(source: &str) -> Self {
        Self::Text(prefix(source, REPLY_EXCERPT_CHARS).to_owned())
    }

    pub(crate) fn plain_emojis(&self, occurrences: &[EmojiOccurrence]) -> Vec<EmojiOccurrence> {
        let Self::Text(text) = self else {
            return Vec::new();
        };
        occurrences
            .iter()
            .take_while(|emoji| emoji.start < text.len())
            .filter(|emoji| {
                text.get(emoji.start..)
                    .is_some_and(|tail| tail.starts_with(&emoji.token()))
            })
            .cloned()
            .collect()
    }

    pub(crate) fn mfm(source: &str) -> (Self, Vec<EmojiOccurrence>) {
        use nyatilake_mfm::TextPart;

        let document = nyatilake_mfm::parse(source);
        let mut text = String::new();
        let mut emojis = Vec::new();
        let mut remaining = REPLY_EXCERPT_CHARS;
        nyatilake_mfm::visit_text(&document, |part| {
            if remaining == 0 {
                return;
            }
            match part {
                TextPart::Text(part) => {
                    let part = prefix(part, remaining);
                    text.push_str(part);
                    remaining -= part.chars().count();
                }
                TextPart::CustomEmoji(name) => {
                    let length = name.len() + 2;
                    if length > remaining {
                        remaining = 0;
                        return;
                    }
                    if is_emoji_name(name) {
                        emojis.push(EmojiOccurrence {
                            start: text.len(),
                            name: name.to_owned(),
                            image_alt: false,
                        });
                    }
                    text.push(':');
                    text.push_str(name);
                    text.push(':');
                    remaining -= length;
                }
            }
        });
        (Self::Text(text), emojis)
    }
}

fn prefix(text: &str, chars: usize) -> &str {
    text.char_indices()
        .nth(chars)
        .map_or(text, |(end, _)| &text[..end])
}

impl ReplyParentSummary {
    pub(crate) fn new(
        public_id: String,
        id: String,
        author: &Account,
        created_at: String,
        visibility: Visibility,
        body: ReplyParentBody,
        excerpt_emojis: Vec<EmojiOccurrence>,
    ) -> Self {
        Self {
            id,
            public_id,
            display_name: author.display_name.clone(),
            name_emojis: author.name_emojis.clone(),
            handle: author.handle(),
            avatar: AvatarSubject::new(
                &author.username,
                &author.display_name,
                author.avatar_url.clone(),
                author.host.clone(),
                author.extension_properties.clone(),
            ),
            created_at,
            visibility,
            body,
            excerpt_emojis,
        }
    }
}

impl From<&Note> for ReplyParentSummary {
    fn from(note: &Note) -> Self {
        let (body, excerpt_emojis) = if let Some(warning) = &note.cw {
            (ReplyParentBody::warning(warning), Vec::new())
        } else if note.is_mfm {
            let (body, mut emojis) = ReplyParentBody::mfm(&note.text);
            emojis.retain(|emoji| note.body_emojis.contains(&emoji.name));
            (body, emojis)
        } else {
            let body = ReplyParentBody::plain(&note.text);
            let emojis = body.plain_emojis(&note.html_emojis);
            (body, emojis)
        };

        Self::new(
            note.public_id.clone(),
            note.id.clone(),
            &note.author,
            note.created_at.clone(),
            note.visibility,
            body,
            excerpt_emojis,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_excerpt_keeps_link_labels_but_not_destinations_or_effects() {
        let url = format!("https://example.org/{}", "a".repeat(REPLY_EXCERPT_CHARS));
        let source = format!("$[spin **사진**]과 [원문]({url})");
        assert_eq!(
            ReplyParentBody::mfm(&source),
            (ReplyParentBody::Text("사진과 원문".into()), Vec::new())
        );
        let prefix = "한".repeat(REPLY_EXCERPT_CHARS);
        assert_eq!(
            ReplyParentBody::plain(&format!("{prefix}끝")),
            ReplyParentBody::Text(prefix)
        );
    }

    #[test]
    fn compact_excerpt_preserves_glyph_offsets_and_literal_shortcodes() {
        let code = "한 `:cat:` **:cat:**";
        let (body, emojis) = ReplyParentBody::mfm(code);
        assert_eq!(body, ReplyParentBody::Text("한 :cat: :cat:".into()));
        assert_eq!(emojis.len(), 1);
        assert_eq!(emojis[0].start, "한 :cat: ".len());
        assert_eq!(emojis[0].name, "cat");

        let plain = ReplyParentBody::plain("한 [:cat:] :not_an_icon:");
        let image = EmojiOccurrence {
            start: "한 ".len(),
            name: "cat".into(),
            image_alt: true,
        };
        assert!(ReplyParentBody::warning("한 [:cat:]")
            .plain_emojis(std::slice::from_ref(&image))
            .is_empty());
        assert_eq!(
            plain.plain_emojis(std::slice::from_ref(&image)),
            vec![image]
        );

        let prefix = "한".repeat(REPLY_EXCERPT_CHARS - 4);
        let source = format!("{prefix}:cat:");
        assert_eq!(
            ReplyParentBody::mfm(&source),
            (ReplyParentBody::Text(prefix.clone()), Vec::new())
        );
        let occurrences = [EmojiOccurrence {
            start: prefix.len(),
            name: "cat".into(),
            image_alt: false,
        }];
        assert!(ReplyParentBody::plain(&source)
            .plain_emojis(&occurrences)
            .is_empty());
    }
}
