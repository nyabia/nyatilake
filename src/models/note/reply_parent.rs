use super::{Account, AvatarSubject, Note, Visibility};
use serde::{Deserialize, Serialize};

pub(crate) const REPLY_EXCERPT_CHARS: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyParentSummary {
    pub id: String,
    pub public_id: String,
    pub display_name: String,
    pub handle: String,
    pub avatar: AvatarSubject,
    pub created_at: String,
    pub visibility: Visibility,
    pub body: ReplyParentBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyParentBody {
    Warning(String),
    Text(String),
}

impl ReplyParentBody {
    pub(crate) fn from_source(source: &str, warning: bool, is_mfm: bool) -> Self {
        let end = source
            .char_indices()
            .nth(REPLY_EXCERPT_CHARS)
            .map_or(source.len(), |(i, _)| i);
        let source = &source[..end];
        if warning {
            Self::Warning(source.to_owned())
        } else if is_mfm {
            Self::Text(nyatilake_mfm::plain_text(source))
        } else {
            Self::Text(source.to_owned())
        }
    }
}

impl ReplyParentSummary {
    pub(crate) fn new(
        public_id: String,
        id: String,
        author: &Account,
        created_at: String,
        visibility: Visibility,
        body: ReplyParentBody,
    ) -> Self {
        Self {
            id,
            public_id,
            display_name: author.display_name.clone(),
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
        }
    }
}

impl From<&Note> for ReplyParentSummary {
    fn from(note: &Note) -> Self {
        Self::new(
            note.public_id.clone(),
            note.id.clone(),
            &note.author,
            note.created_at.clone(),
            note.visibility,
            ReplyParentBody::from_source(
                note.cw.as_deref().unwrap_or(&note.text),
                note.cw.is_some(),
                note.is_mfm,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_excerpt_keeps_link_labels_but_not_destinations_or_effects() {
        let source = "$[spin **사진**]과 [원문](https://example.org/private-path)";
        assert_eq!(
            ReplyParentBody::from_source(source, false, true),
            ReplyParentBody::Text("사진과 원문".into())
        );
        assert_eq!(
            ReplyParentBody::from_source(source, true, true),
            ReplyParentBody::Warning(source.into())
        );
        let prefix = "한".repeat(REPLY_EXCERPT_CHARS);
        assert_eq!(
            ReplyParentBody::from_source(&format!("{prefix}끝"), false, false),
            ReplyParentBody::Text(prefix)
        );
    }
}
