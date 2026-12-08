use super::{text_prefix, ContextNotes};
use crate::models::{
    account::Account,
    note::{ReplyParentBody, ReplyParentSummary, REPLY_EXCERPT_CHARS},
    note_id::note_path_id,
};
use crate::server::{
    note_access::parse_visibility,
    note_row::NoteRow,
    schema::{mutes, notes},
};
use chrono::{DateTime, Utc};
use diesel::{dsl::case_when, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};

#[derive(Queryable)]
pub(super) struct Source {
    id: String,
    public_id: Option<String>,
    pub author_id: String,
    created_at: DateTime<Utc>,
    visibility: String,
    warning: bool,
    is_mfm: bool,
    excerpt: String,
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
            text_prefix(
                case_when(notes::cw.is_not_null(), notes::cw.assume_not_null())
                    .otherwise(notes::text),
                REPLY_EXCERPT_CHARS as i32,
            ),
        ))
        .load(conn)
        .await
}

impl Source {
    pub fn project(self, author: &Account) -> ReplyParentSummary {
        ReplyParentSummary::new(
            self.public_id.unwrap_or_else(|| note_path_id(&self.id)),
            self.id,
            author,
            self.created_at.to_rfc3339(),
            parse_visibility(&self.visibility),
            ReplyParentBody::from_source(&self.excerpt, self.warning, self.is_mfm),
        )
    }
}
