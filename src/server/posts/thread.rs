use super::{hydration::hydrate, share};
use crate::models::{
    feed::FeedPage,
    note::{Note, NoteThread},
    note_id::{note_db_id, note_path_id},
};
use crate::server::{
    auth, db,
    feeds::page,
    note_access::visible_notes,
    note_row::NoteRow,
    schema::{note_redrafts, notes},
};
use diesel::{pg::Pg, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn lookup_notes(ids: Vec<String>) -> Result<Vec<Note>, ServerFnError> {
    let user = auth::require_user().await?;
    lookup_notes_as(ids, Some(&user.id)).await
}

pub async fn lookup_notes_as(
    ids: Vec<String>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    if ids.len() > 200 || ids.iter().any(|id| id.len() > 64) {
        return Err(auth::error(400, "한 번에 조회할 글이 너무 많습니다."));
    }
    let mut conn = db::connection().await?;
    let rows = visible_notes(viewer)
        .filter(notes::id.eq_any(ids))
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    hydrate(&mut conn, rows, viewer).await
}

pub(in crate::server) fn note_ids_for_path(
    id: &str,
) -> notes::BoxedQuery<'static, Pg, diesel::sql_types::Text> {
    notes::table
        .filter(
            notes::id
                .eq(note_db_id(id))
                .or(notes::misskey_id.eq(id.to_owned())),
        )
        // Choose the identity before checking visibility. A hidden imported id
        // must not fall through to a different note with a colliding short id.
        .order(notes::misskey_id.eq(id.to_owned()).desc().nulls_last())
        .limit(1)
        .select(notes::id)
        .into_boxed()
}

/// A redraft receipt is only a web redirect, and only to its immediate, still
/// readable public/home replacement. It never joins two ActivityPub identities.
pub(in crate::server) async fn redraft_destination(
    id: &str,
    viewer: Option<&str>,
) -> Result<Option<String>, ServerFnError> {
    let mut conn = db::connection().await?;
    let open = ["public", "home"];
    let source = diesel::alias!(notes as redraft_source);
    let replacement = note_redrafts::table
        .inner_join(source.on(source.field(notes::id).eq(note_redrafts::source_id)))
        .filter(source.field(notes::id).eq_any(note_ids_for_path(id)))
        .filter(source.field(notes::deleted_at).is_not_null())
        .filter(source.field(notes::local_author))
        .filter(source.field(notes::visibility).eq_any(open))
        .select(note_redrafts::replacement_id);

    let target = visible_notes(viewer)
        .filter(notes::id.nullable().eq_any(replacement))
        .filter(notes::visibility.eq_any(open))
        .select((notes::id, notes::misskey_id))
        .first::<(String, Option<String>)>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?;
    Ok(target.map(|(id, imported)| imported.unwrap_or_else(|| note_path_id(&id))))
}

pub(super) async fn note_for_url(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<NoteRow, ServerFnError> {
    visible_notes(viewer)
        .filter(notes::id.eq_any(note_ids_for_path(id)))
        .select(NoteRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))
}

pub async fn thread(id: String) -> Result<NoteThread, ServerFnError> {
    let user = auth::current_user().await?;
    thread_as(id, user.as_ref().map(|u| u.id.as_str())).await
}

pub async fn thread_as(id: String, viewer: Option<&str>) -> Result<NoteThread, ServerFnError> {
    let mut conn = db::connection().await?;
    read_thread(&mut conn, &id, viewer).await
}

pub(super) async fn read_thread(
    conn: &mut AsyncPgConnection,
    id: &str,
    viewer: Option<&str>,
) -> Result<NoteThread, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let note = hydrate(conn, vec![row], viewer)
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
    let content = note.renote_target.as_deref().unwrap_or(&note);
    let parent = if let Some(parent_id) = content.reply_to.as_ref().filter(|_| !content.pure_renote)
    {
        let parent = visible_notes(viewer)
            .filter(notes::id.eq(parent_id.clone()))
            .select(NoteRow::as_select())
            .first::<NoteRow>(conn)
            .await
            .optional()
            .map_err(db::internal)?;
        match parent {
            Some(parent) => hydrate(conn, vec![parent], viewer).await?.pop(),
            None => None,
        }
    } else {
        None
    };

    let replies = if content.pure_renote {
        FeedPage {
            items: Vec::new(),
            next_cursor: None,
        }
    } else {
        page(
            conn,
            visible_notes(viewer).filter(notes::reply_to.eq(content.id.clone())),
            None,
            viewer,
        )
        .await?
    };
    Ok(NoteThread {
        share: share::note(&note, viewer),
        note,
        parent,
        replies,
    })
}

pub async fn replies(id: String, before: Option<String>) -> Result<FeedPage, ServerFnError> {
    let user = auth::current_user().await?;
    let viewer = user.as_ref().map(|u| u.id.as_str());
    let mut conn = db::connection().await?;
    read_replies(&mut conn, &id, before, viewer).await
}

pub(super) async fn read_replies(
    conn: &mut AsyncPgConnection,
    id: &str,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let id = if row.pure_renote {
        let note = hydrate(conn, vec![row], viewer).await?.pop();
        let Some(target) = note.and_then(|note| note.renote_target) else {
            return Ok(FeedPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        target.id
    } else {
        row.id
    };
    page(
        conn,
        visible_notes(viewer).filter(notes::reply_to.eq(id)),
        before,
        viewer,
    )
    .await
}
