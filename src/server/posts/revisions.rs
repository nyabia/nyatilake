use super::{publication::store_mentions, thread::note_for_url};
use crate::models::note::{NoteRevision, NoteRevisions};
use crate::server::accounts::UserRow;
use crate::server::{
    auth,
    db::{self, TransactionError},
    federation::outgoing,
    note_row::NoteRow,
    outbox::{emit_event, ensure_outbox_budget},
    schema::{accounts, media, note_mentions, note_polls, note_revisions as rev, notes},
    text_plugin,
};
use chrono::{DateTime, Utc};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

const HISTORY_PAGE_SIZE: usize = 20;

fn revision_row(
    (revision, at, body, cw): (i32, DateTime<Utc>, String, Option<String>),
) -> NoteRevision {
    NoteRevision {
        revision,
        revised_at: at.to_rfc3339(),
        body,
        cw,
    }
}

pub(crate) async fn history(
    id: String,
    before: Option<i32>,
    viewer: Option<&str>,
) -> Result<NoteRevisions, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run::<_, TransactionError, _>(async |conn| {
            let note = note_for_url(conn, viewer, &id).await?;
            let mut query = rev::table.filter(rev::note_id.eq(&note.id)).into_boxed();
            if let Some(before) = before {
                query = query.filter(rev::revision.lt(before));
            }
            let mut rows = query
                .order(rev::revision.desc())
                .limit((HISTORY_PAGE_SIZE + 1) as i64)
                .select((rev::revision, rev::revised_at, rev::body, rev::cw))
                .load::<(i32, DateTime<Utc>, String, Option<String>)>(conn)
                .await?;
            let older_neighbor = if rows.len() > HISTORY_PAGE_SIZE {
                rows.pop().map(revision_row)
            } else {
                None
            };
            let next_before = older_neighbor
                .as_ref()
                .map(|_| rows[HISTORY_PAGE_SIZE - 1].0);
            let mut items: Vec<_> = rows.into_iter().map(revision_row).collect();
            if items.is_empty() && before.is_none() {
                items.push(NoteRevision {
                    revision: 0,
                    revised_at: note.created_at.to_rfc3339(),
                    body: note.text,
                    cw: note.cw,
                });
            }
            let editable = !note.pure_renote && viewer == Some(note.author_id.as_str());
            let (remote, properties) = accounts::table
                .find(&note.author_id)
                .select((accounts::host.is_not_null(), accounts::extension_properties))
                .first::<(bool, serde_json::Value)>(conn)
                .await?;
            Ok(NoteRevisions {
                editable,
                allow_quotes: (editable && matches!(note.visibility.as_str(), "public" | "home"))
                    .then_some(note.allow_quotes),
                note_id: note.id,
                remote,
                extension_properties: crate::server::federation::properties::public_projection(
                    &properties,
                ),
                items,
                older_neighbor,
                next_before,
            })
        })
        .await
        .map_err(|err| err.0)
}

pub(in crate::server) async fn latest(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> diesel::QueryResult<Option<(i32, DateTime<Utc>)>> {
    rev::table
        .filter(rev::note_id.eq(id))
        .order(rev::revision.desc())
        .select((rev::revision, rev::revised_at))
        .first(conn)
        .await
        .optional()
}

async fn record(
    conn: &mut AsyncPgConnection,
    id: &str,
    revision: i32,
    at: DateTime<Utc>,
    body: &str,
    cw: Option<&str>,
) -> diesel::QueryResult<()> {
    diesel::insert_into(rev::table)
        .values((
            rev::note_id.eq(id),
            rev::revision.eq(revision),
            rev::revised_at.eq(at),
            rev::body.eq(body),
            rev::cw.eq(cw),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(in crate::server) async fn replace_locked(
    conn: &mut AsyncPgConnection,
    old: &NoteRow,
    prior: i32,
    at: DateTime<Utc>,
    body: &str,
    cw: Option<&str>,
    is_mfm: bool,
) -> Result<(), TransactionError> {
    if prior == 0 {
        record(
            conn,
            &old.id,
            0,
            old.created_at,
            &old.text,
            old.cw.as_deref(),
        )
        .await?;
    }
    let revision = prior
        .checked_add(1)
        .ok_or_else(|| auth::error(409, "더 이상 수정 이력을 추가할 수 없습니다."))?;
    record(conn, &old.id, revision, at, body, cw).await?;
    let version = diesel::update(notes::table.find(&old.id))
        .set((
            notes::text.eq(body),
            notes::cw.eq(cw),
            notes::is_mfm.eq(is_mfm),
            notes::version.eq(notes::version + 1),
        ))
        .returning(notes::version)
        .get_result::<i64>(conn)
        .await?;
    ensure_outbox_budget(conn).await?;
    emit_event(
        conn,
        "note.edited",
        &old.id,
        version,
        serde_json::json!({"note_id":old.id}),
    )
    .await?;
    Ok(())
}

fn check_size(body: &str, cw: Option<&str>) -> Result<(), ServerFnError> {
    if body.chars().count() > 5000 || cw.is_some_and(|s| s.chars().count() > 200) {
        return Err(auth::error(
            400,
            "본문은 5000자, 내용 경고는 200자까지 작성할 수 있습니다.",
        ));
    }
    Ok(())
}

pub(crate) async fn edit(
    user: &UserRow,
    id: String,
    expected_revision: i32,
    mut body: String,
    cw: Option<String>,
    allow_quotes: Option<bool>,
) -> Result<(), ServerFnError> {
    let cw = cw.filter(|s| !s.is_empty());
    check_size(&body, cw.as_deref())?;
    let execution = if !body.is_empty() {
        let mut conn = db::connection().await?;
        let previous = notes::table
            .find(&id)
            .filter(notes::author_id.eq(&user.id))
            .filter(notes::deleted_at.is_null())
            .filter(notes::pure_renote.eq(false))
            .select(notes::text)
            .first::<String>(&mut *conn)
            .await
            .optional()
            .map_err(db::internal)?
            .ok_or_else(|| auth::error(404, "수정할 수 있는 글을 찾을 수 없습니다."))?;
        if latest(&mut conn, &id)
            .await
            .map_err(db::internal)?
            .map_or(0, |(n, _)| n)
            != expected_revision
        {
            return Err(auth::error(
                409,
                "다른 곳에서 글을 수정했습니다. 최신 이력을 확인해 주세요.",
            ));
        }
        drop(conn);
        if previous != body {
            let execution = text_plugin::prepare(user, &mut body).await?;
            check_size(&body, cw.as_deref())?;
            execution
        } else {
            None
        }
    } else {
        None
    };
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async move |conn| {
            edit_locked(
                conn,
                &user.id,
                &id,
                EditData {
                    expected_revision,
                    body: &body,
                    cw: cw.as_deref(),
                    allow_quotes,
                    execution,
                },
            )
            .await
        })
        .await
        .map_err(|err| err.0)
}

pub(super) struct EditData<'a> {
    pub(super) expected_revision: i32,
    pub(super) body: &'a str,
    pub(super) cw: Option<&'a str>,
    pub(super) allow_quotes: Option<bool>,
    pub(super) execution: Option<text_plugin::Execution>,
}

pub(super) async fn edit_locked(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    id: &str,
    edit: EditData<'_>,
) -> Result<(), TransactionError> {
    let EditData {
        expected_revision,
        body,
        cw,
        allow_quotes,
        execution,
    } = edit;
    let note = notes::table
        .find(id)
        .filter(notes::author_id.eq(user_id))
        .filter(notes::local_author)
        .filter(notes::reference_only.eq(false))
        .filter(notes::deleted_at.is_null())
        .filter(notes::pure_renote.eq(false))
        .for_update()
        .select(NoteRow::as_select())
        .first::<NoteRow>(conn)
        .await
        .optional()?
        .ok_or_else(|| auth::error(404, "수정할 수 있는 글을 찾을 수 없습니다."))?;
    let prior = latest(conn, id).await?.map_or(0, |(n, _)| n);
    if prior != expected_revision {
        return Err(auth::error(
            409,
            "다른 곳에서 글을 수정했습니다. 최신 이력을 확인해 주세요.",
        )
        .into());
    }
    text_plugin::check_publication(conn, user_id, execution).await?;
    let quote_change = allow_quotes.filter(|allowed| {
        *allowed != note.allow_quotes && matches!(note.visibility.as_str(), "public" | "home")
    });
    let body_changed = note.text != body;
    if !body_changed && note.cw.as_deref() == cw && quote_change.is_none() {
        return Ok(());
    }
    if (body_changed || note.cw.as_deref() != cw) && body.trim().is_empty() {
        let (file, poll) = diesel::select((
            exists(media::table.filter(media::note_id.eq(id))),
            exists(note_polls::table.find(id)),
        ))
        .get_result::<(bool, bool)>(conn)
        .await?;
        if !file && !poll && note.renote_of.is_none() {
            return Err(auth::error(400, "본문 또는 첨부 파일을 넣어 주세요.").into());
        }
    }
    if let Some(allowed) = quote_change {
        diesel::update(notes::table.find(id))
            .set(notes::allow_quotes.eq(allowed))
            .execute(conn)
            .await?;
    }
    let at = Utc::now();
    let is_mfm = note.is_mfm || body_changed;
    replace_locked(conn, &note, prior, at, body, cw, is_mfm).await?;
    if body_changed {
        let mut handles = crate::models::mentions::mention_handles(body);
        crate::server::direct::normalize_handles(&mut handles);
        if handles.len() > 32 {
            return Err(auth::error(400, "멘션은 글 하나에 32명까지 가능합니다.").into());
        }
        diesel::delete(note_mentions::table.filter(note_mentions::note_id.eq(id)))
            .execute(conn)
            .await?;
        store_mentions(conn, id, user_id, &handles, None).await?;
    }
    outgoing::enqueue_edited(conn, id, at).await?;
    Ok(())
}
