use super::{text_prefix, ContextNotes};
use crate::models::{
    account::Account,
    emoji::EmojiOccurrence,
    note::{ReplyParentBody, ReplyParentSummary, REPLY_EXCERPT_CHARS},
    note_html::text::LEGACY_STRIKE,
    note_id::note_path_id,
};
use crate::server::{
    emojis::body::Resolved,
    note_access::parse_visibility,
    note_row::NoteRow,
    schema::{mutes, notes},
};
use chrono::{DateTime, Utc};
use diesel::{dsl::case_when, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::HashSet;

#[derive(Queryable)]
struct Row {
    id: String,
    public_id: Option<String>,
    author_id: String,
    created_at: DateTime<Utc>,
    visibility: String,
    warning: bool,
    is_mfm: bool,
    excerpt: String,
}

pub(super) struct Source {
    pub id: String,
    pub author_id: String,
    public_id: Option<String>,
    created_at: DateTime<Utc>,
    visibility: String,
    body: ReplyParentBody,
    mfm_emojis: Option<Vec<EmojiOccurrence>>,
}

pub(super) async fn load(
    conn: &mut AsyncPgConnection,
    rows: &[NoteRow],
    viewer: Option<&str>,
    context_notes: ContextNotes,
) -> QueryResult<Vec<Source>> {
    let ids: Vec<_> = rows
        .iter()
        .filter_map(|row| row.reply_to.as_deref())
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut query = context_notes(viewer).filter(notes::id.eq_any(ids));
    if let Some(viewer) = viewer {
        query = query.filter(
            notes::author_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer))
                    .select(mutes::muted_id),
            ),
        );
    }

    query
        .select((
            notes::id,
            notes::misskey_id,
            notes::author_id,
            notes::created_at,
            notes::visibility,
            notes::cw.is_not_null(),
            notes::is_mfm,
            case_when(
                notes::cw.is_not_null(),
                text_prefix(notes::cw.assume_not_null(), REPLY_EXCERPT_CHARS as i32),
            )
            .when(notes::is_mfm, notes::text)
            .otherwise(text_prefix(notes::text, REPLY_EXCERPT_CHARS as i32)),
        ))
        .load::<Row>(conn)
        .await
        .map(|rows| rows.into_iter().map(Source::from).collect())
}

impl From<Row> for Source {
    fn from(row: Row) -> Self {
        let (body, mfm_emojis) = if row.warning {
            (ReplyParentBody::Warning(row.excerpt), None)
        } else if row.is_mfm {
            let (body, emojis) = ReplyParentBody::mfm(&row.excerpt);
            (body, Some(emojis))
        } else {
            (ReplyParentBody::Text(row.excerpt), None)
        };
        Self {
            id: row.id,
            author_id: row.author_id,
            public_id: row.public_id,
            created_at: row.created_at,
            visibility: row.visibility,
            body,
            mfm_emojis,
        }
    }
}

impl Source {
    pub fn mfm_emoji_names(&self) -> impl Iterator<Item = &str> {
        self.mfm_emojis
            .iter()
            .flatten()
            .map(|emoji| emoji.name.as_str())
    }

    pub fn needs_remote_body(&self) -> bool {
        if let Some(emojis) = &self.mfm_emojis {
            !emojis.is_empty()
        } else {
            match &self.body {
                ReplyParentBody::Text(text) => text.contains([':', LEGACY_STRIKE]),
                ReplyParentBody::Warning(text) => text.contains(LEGACY_STRIKE),
            }
        }
    }

    pub fn project(
        self,
        author: &Account,
        names: &HashSet<String>,
        remote: Option<&Resolved>,
    ) -> ReplyParentSummary {
        let body = match (&self.body, remote) {
            (ReplyParentBody::Warning(_), Some(source)) => source
                .restored_warning
                .as_deref()
                .map(ReplyParentBody::warning),
            (ReplyParentBody::Text(_), Some(source)) => {
                source.restored_text.as_deref().map(ReplyParentBody::plain)
            }
            _ => None,
        }
        .unwrap_or(self.body);
        let excerpt_emojis = if let Some(mut emojis) = self.mfm_emojis {
            emojis.retain(|emoji| names.contains(&emoji.name));
            emojis
        } else {
            remote.map_or_else(Vec::new, |source| body.plain_emojis(&source.html_emojis))
        };
        ReplyParentSummary::new(
            self.public_id.unwrap_or_else(|| note_path_id(&self.id)),
            self.id,
            author,
            self.created_at.to_rfc3339(),
            parse_visibility(&self.visibility),
            body,
            excerpt_emojis,
        )
    }
}
