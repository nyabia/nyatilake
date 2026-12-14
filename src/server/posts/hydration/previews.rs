use super::{text_prefix, ContextNotes};
use crate::models::{
    account::{Account, AvatarSubject},
    emoji::EmojiOccurrence,
    note::RenotePreview,
    note_html::{text::LEGACY_STRIKE, HtmlBody},
    note_id::note_path_id,
};
use crate::server::{
    emojis::body::Resolved, note_history::Content, note_row::NoteRow, schema::notes,
};
use diesel::{dsl::case_when, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::{BTreeMap, HashMap, HashSet};

const LIMIT: i32 = 280;

#[derive(Queryable)]
pub(super) struct Source {
    pub id: String,
    public_id: Option<String>,
    pub author_id: String,
    excerpt: String,
    pub cw: bool,
    pub mfm_source: Option<String>,
    quoted: bool,
    nested: bool,
}

pub(super) async fn load(
    conn: &mut AsyncPgConnection,
    rows: &[NoteRow],
    viewer: Option<&str>,
    blocked: &HashSet<String>,
    boost_targets: &HashMap<String, usize>,
    quote_context_notes: ContextNotes,
) -> QueryResult<Vec<Source>> {
    let mut quotes = Vec::new();
    let mut boosts = Vec::new();
    for row in rows.iter().filter(|row| !blocked.contains(&row.id)) {
        let Some(id) = row.renote_of.as_deref() else {
            continue;
        };
        if !row.pure_renote {
            quotes.push(id);
        } else if boost_targets.contains_key(id) {
            boosts.push(id);
        }
    }
    if quotes.is_empty() && boosts.is_empty() {
        return Ok(Vec::new());
    }

    // Only inspect the immediate target row. A nested quote is a boolean, not a
    // second target ID to hydrate. Pure boosts already carry the original note.
    let quoted = || {
        notes::visibility
            .eq_any(["public", "home"])
            .and(notes::pure_renote.eq(false))
            .and(notes::id.eq_any(&quotes))
    };
    quote_context_notes(viewer)
        .filter(quoted().or(notes::id.eq_any(boosts)))
        .select((
            notes::id,
            notes::misskey_id,
            notes::author_id,
            text_prefix(
                case_when(notes::cw.is_not_null(), notes::cw.assume_not_null())
                    .otherwise(notes::text),
                LIMIT,
            ),
            notes::cw.is_not_null(),
            case_when(
                notes::is_mfm
                    .and(notes::cw.is_null())
                    .and(quoted().or(text_prefix(notes::text, LIMIT).like("%:%"))),
                notes::text,
            ),
            quoted(),
            notes::cw
                .is_null()
                .and(notes::pure_renote.eq(false))
                .and(notes::renote_of.is_not_null()),
        ))
        .load(conn)
        .await
}

impl Source {
    pub fn needs_remote_body(&self) -> bool {
        self.excerpt.contains(LEGACY_STRIKE)
            || !self.cw
                && (self.excerpt.contains(':')
                    || (self.quoted
                        && self
                            .mfm_source
                            .as_ref()
                            .is_none_or(|text| text.contains([':', '@']))))
    }

    pub fn project(
        self,
        author: &Account,
        document: Option<&nyatilake_mfm::Document>,
        names: &HashSet<String>,
        remote: Option<&Resolved>,
        local_domain: &str,
        content: Option<&Content>,
    ) -> Projected {
        let excerpt = remote
            .and_then(|source| {
                if self.cw {
                    source.restored_warning.as_deref()
                } else {
                    source.restored_text.as_deref()
                }
            })
            .map(|text| text.chars().take(LIMIT as usize).collect())
            .unwrap_or(self.excerpt);
        let remote = remote.filter(|_| !self.cw);
        let mut html = if !self.quoted || self.cw {
            None
        } else if let Some(doc) = document {
            let empty = BTreeMap::new();
            Some(HtmlBody::mfm_quote_excerpt(
                doc,
                LIMIT as usize,
                names,
                author.host.as_deref(),
                local_domain,
                remote.map_or(&empty, |r| &r.mfm_mention_urls),
            ))
        } else {
            remote
                .and_then(|r| r.body.as_ref())
                .map(|body| body.static_excerpt(LIMIT as usize))
        };
        let literal_leaves = html
            .as_mut()
            .map(HtmlBody::take_quote_literals)
            .unwrap_or_default();

        let (excerpt, excerpt_emojis) = document
            .filter(|_| {
                !names.is_empty()
                    && self
                        .mfm_source
                        .as_ref()
                        .is_some_and(|text| text.contains(':'))
            })
            .and_then(|doc| emoji_excerpt(doc, names, LIMIT as usize))
            .unwrap_or_else(|| {
                let emojis = remote
                    .into_iter()
                    .flat_map(|r| &r.html_emojis)
                    .filter(|emoji| {
                        excerpt
                            .get(emoji.start..)
                            .is_some_and(|tail| tail.starts_with(&emoji.token()))
                    })
                    .cloned()
                    .collect();
                (excerpt, emojis)
            });
        let content = content.filter(|_| !self.cw);
        Projected {
            quoted: self.quoted,
            summary: RenotePreview {
                public_id: self.public_id.unwrap_or_else(|| note_path_id(&self.id)),
                id: self.id,
                author: author.display_name.clone(),
                author_name_emojis: author.name_emojis.clone(),
                author_avatar: self.quoted.then(|| {
                    AvatarSubject::new(
                        &author.username,
                        &author.display_name,
                        author.avatar_url.clone(),
                        author.host.clone(),
                        author.extension_properties.clone(),
                    )
                }),
                remote_emojis: author.host.is_some()
                    && (!excerpt_emojis.is_empty() || html.is_some()),
                title: content.and_then(|c| c.title.clone()),
                poll: content.is_some_and(|c| c.poll.is_some()),
                excerpt,
                excerpt_emojis,
                warning_only: self.cw,
                has_nested_quote: self.nested,
                html: None,
                mention_media: Default::default(),
                literal_leaves: Vec::new(),
            },
            html,
            literal_leaves,
        }
    }
}

pub(super) struct Projected {
    quoted: bool,
    summary: RenotePreview,
    html: Option<HtmlBody>,
    literal_leaves: Vec<usize>,
}

impl Projected {
    pub fn mention_body(&self) -> Option<&HtmlBody> {
        self.html.as_ref()
    }

    pub fn for_share(
        &self,
        pure: bool,
        mention_media: Option<&crate::models::mentions::MentionMedia>,
    ) -> Option<RenotePreview> {
        (pure || self.quoted).then(|| {
            let mut preview = self.summary.clone();
            if pure {
                // The full original is already in renote_target.
                preview.author_avatar = None;
                preview.has_nested_quote = false;
            } else {
                preview.html = self.html.clone();
                if let Some(media) = mention_media {
                    preview.mention_media.clone_from(media);
                }
                preview.literal_leaves.clone_from(&self.literal_leaves);
            }
            preview
        })
    }
}

fn emoji_excerpt(
    document: &nyatilake_mfm::Document,
    names: &HashSet<String>,
    limit: usize,
) -> Option<(String, Vec<EmojiOccurrence>)> {
    use nyatilake_mfm::TextPart;
    let mut text = String::new();
    let mut emojis = Vec::new();
    let mut remaining = limit;

    nyatilake_mfm::visit_text(document, |part| {
        if remaining == 0 {
            return;
        }
        match part {
            TextPart::CustomEmoji(name) => {
                let token = format!(":{name}:");
                let length = token.chars().count();
                if remaining >= length && names.contains(name) {
                    emojis.push(EmojiOccurrence {
                        start: text.len(),
                        name: name.to_owned(),
                        image_alt: false,
                    });
                }
                text.extend(token.chars().take(remaining));
                remaining = remaining.saturating_sub(length);
            }
            TextPart::Text(part) => {
                let start = text.len();
                text.extend(part.chars().take(remaining));
                remaining -= text[start..].chars().count();
            }
        }
    });
    (!emojis.is_empty()).then_some((text, emojis))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_excerpt_tracks_emoji_at_utf8_offsets_without_replacing_code() {
        let parsed = nyatilake_mfm::parse("고양이 `:cat:` **:cat:** :unknown:");
        let (text, emojis) = emoji_excerpt(&parsed, &HashSet::from(["cat".into()]), 280).unwrap();
        assert_eq!(text, "고양이 :cat: :cat: :unknown:");
        assert_eq!(
            emojis,
            vec![EmojiOccurrence {
                start: "고양이 :cat: ".len(),
                name: "cat".into(),
                image_alt: false,
            }]
        );
        let parsed = nyatilake_mfm::parse(&format!("{} :cat:", "가".repeat(276)));
        assert_eq!(
            emoji_excerpt(&parsed, &HashSet::from(["cat".into()]), 280),
            None
        );
    }
}
