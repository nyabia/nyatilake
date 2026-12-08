use super::ContextNotes;
use crate::models::note::Attachment;
use crate::server::{
    accounts::AccountRow,
    db,
    media::row::MediaRow,
    note_row::NoteRow,
    schema::{bookmarks, media, mutes, notes},
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{HashMap, HashSet};

pub(super) async fn append_renote_targets(
    conn: &mut AsyncPgConnection,
    rows: &mut Vec<NoteRow>,
    viewer: Option<&str>,
    context_notes: ContextNotes,
) -> diesel::QueryResult<HashMap<String, usize>> {
    let ids: Vec<_> = rows
        .iter()
        .filter(|r| r.pure_renote)
        .filter_map(|r| r.renote_of.as_deref())
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut query = context_notes(viewer)
        .filter(notes::id.eq_any(ids))
        .filter(notes::pure_renote.eq(false));
    if let Some(viewer) = viewer {
        let muted = mutes::table
            .filter(mutes::muter_id.eq(viewer))
            .select(mutes::muted_id);
        query = query.filter(notes::author_id.ne_all(muted));
    }
    let targets = query
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await?;
    let mut positions = HashMap::with_capacity(targets.len());
    for (index, row) in rows.iter().enumerate() {
        positions.insert(row.id.clone(), index);
    }
    let mut visible = HashMap::with_capacity(targets.len());
    for target in targets {
        let index = positions.get(&target.id).copied().unwrap_or(rows.len());
        visible.insert(target.id.clone(), index);
        if index == rows.len() {
            rows.push(target);
        } else {
            rows[index] = target;
        }
    }
    Ok(visible)
}

pub(super) async fn local_attachments(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
    rows: &[NoteRow],
    authors: &HashMap<String, AccountRow>,
) -> Result<HashMap<String, Vec<Attachment>>, ServerFnError> {
    let attachments = media::table
        .filter(media::note_id.eq_any(ids))
        .order((
            media::note_id,
            media::note_position.asc().nulls_last(),
            media::created_at,
            media::id,
        ))
        .select(MediaRow::as_select())
        .load::<MediaRow>(conn)
        .await
        .map_err(db::internal)?;
    let public: HashSet<_> =
        if !attachments.is_empty() && crate::server::config().uses_public_media() {
            rows.iter()
                .filter(|r| matches!(r.visibility.as_str(), "public" | "home"))
                .filter(|r| authors.get(&r.author_id).is_some_and(|a| a.host.is_none()))
                .map(|r| r.id.as_str())
                .collect()
        } else {
            HashSet::new()
        };

    let mut by_note = HashMap::<String, Vec<Attachment>>::new();
    for row in attachments {
        let mut attachment = row.attachment();
        if let Some(id) = row.note_id {
            if public.contains(id.as_str()) {
                attachment.url = crate::server::media::public_object_url(&row.storage_key)
                    .map_err(db::internal)?
                    .into();
                if let Some(key) = &row.preview_storage_key {
                    attachment.preview_url = Some(
                        crate::server::media::public_object_url(key)
                            .map_err(db::internal)?
                            .into(),
                    );
                }
            }
            by_note.entry(id).or_default().push(attachment);
        }
    }
    Ok(by_note)
}

#[derive(Default)]
pub(super) struct ViewerMarks {
    pub(super) bookmarks: HashSet<String>,
    pub(super) renotes: HashMap<String, String>,
}

pub(super) async fn viewer_marks(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
    viewer: Option<&str>,
) -> diesel::QueryResult<ViewerMarks> {
    let Some(viewer) = viewer else {
        return Ok(ViewerMarks::default());
    };
    let saved = bookmarks::table
        .filter(bookmarks::account_id.eq(viewer))
        .filter(bookmarks::note_id.eq_any(ids))
        .select(bookmarks::note_id)
        .load::<String>(conn)
        .await?;
    let own = notes::table
        .filter(notes::author_id.eq(viewer))
        .filter(notes::renote_of.eq_any(ids))
        .filter(notes::pure_renote)
        .filter(notes::deleted_at.is_null())
        .select((notes::renote_of.assume_not_null(), notes::id))
        .distinct_on(notes::renote_of)
        .order((notes::renote_of, notes::id.desc()))
        .load::<(String, String)>(conn)
        .await?;
    Ok(ViewerMarks {
        bookmarks: saved.into_iter().collect(),
        renotes: own.into_iter().collect(),
    })
}
