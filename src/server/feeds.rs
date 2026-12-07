pub(super) mod global;
mod home;

use super::{
    accounts::UserRow,
    auth,
    db::{self, TransactionError},
    note_access::visible_notes,
    note_row::NoteRow,
    posts::hydration::{self, hydrate},
    schema::{accounts, blocks, mutes, notes, renote_mutes},
    sql::federation_has_rule,
};
use crate::models::feed::{FeedKind, FeedPage};
use diesel::{dsl::exists, pg::Pg, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(super) const PAGE_SIZE: i64 = 20;

pub(super) async fn page(
    conn: &mut AsyncPgConnection,
    query: notes::BoxedQuery<'static, Pg>,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    let rows = page_rows(conn, query, before).await?;
    page_from_rows(conn, rows, viewer, false).await
}

async fn page_rows(
    conn: &mut AsyncPgConnection,
    mut query: notes::BoxedQuery<'static, Pg>,
    before: Option<String>,
) -> Result<Vec<NoteRow>, ServerFnError> {
    if let Some(before) = before {
        if before.len() > 64 {
            return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
        }
        query = query.filter(notes::id.lt(before));
    }
    query
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)
}

async fn page_from_rows(
    conn: &mut AsyncPgConnection,
    mut rows: Vec<NoteRow>,
    viewer: Option<&str>,
    global: bool,
) -> Result<FeedPage, ServerFnError> {
    let has_more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    let next_cursor = if has_more {
        rows.last().map(|n| n.id.clone())
    } else {
        None
    };
    let items = if global {
        hydration::hydrate_global(conn, rows, viewer).await?
    } else {
        hydrate(conn, rows, viewer).await?
    };
    Ok(FeedPage { items, next_cursor })
}

pub async fn feed(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    feed_as(kind, before, ceiling, auth::require_user().await?).await
}

pub(super) fn personal_notes(viewer: &str) -> notes::BoxedQuery<'static, Pg> {
    let mut query = visible_notes(Some(viewer)).filter(
        notes::author_id.ne_all(
            mutes::table
                .filter(mutes::muter_id.eq(viewer.to_owned()))
                .select(mutes::muted_id),
        ),
    );
    query = query.filter(
        notes::pure_renote.eq(false).or(notes::author_id.ne_all(
            renote_mutes::table
                .filter(renote_mutes::muter_id.eq(viewer.to_owned()))
                .select(renote_mutes::muted_id),
        )),
    );
    let original = diesel::alias!(notes as renote_original);
    let muted = mutes::table
        .filter(mutes::muted_id.eq(accounts::id))
        .filter(mutes::muter_id.eq(viewer.to_owned()))
        .select(mutes::muted_id);
    let blocked = blocks::table
        .filter(
            blocks::blocker_id
                .eq(accounts::id)
                .and(blocks::blocked_id.eq(viewer.to_owned()))
                .or(blocks::blocker_id
                    .eq(viewer.to_owned())
                    .and(blocks::blocked_id.eq(accounts::id))),
        )
        .select(blocks::blocker_id);
    let hidden_original = original
        .inner_join(accounts::table.on(accounts::id.eq(original.field(notes::author_id))))
        .filter(original.field(notes::id).nullable().eq(notes::renote_of))
        .filter(
            original
                .field(notes::deleted_at)
                .is_not_null()
                .or(accounts::is_suspended)
                .or(federation_has_rule(accounts::host, "blocked"))
                .or(exists(muted))
                .or(exists(blocked)),
        )
        .select(original.field(notes::id));
    query.filter(
        notes::pure_renote
            .eq(false)
            .or(diesel::dsl::not(exists(hidden_original))),
    )
}

pub(super) fn local_notes(viewer: &str, ceiling: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    let mut query = personal_notes(viewer)
        .filter(notes::local_author)
        .filter(notes::visibility.eq("public"));
    if let Some(ceiling) = ceiling {
        query = query.filter(notes::id.le(ceiling.to_owned()));
    }
    query
}

pub(super) async fn social_rows(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    before: Option<&str>,
    ceiling: Option<&str>,
) -> diesel::QueryResult<Vec<NoteRow>> {
    let mut local = local_notes(viewer, ceiling);
    if let Some(before) = before {
        local = local.filter(notes::id.lt(before.to_owned()));
    }
    let mut ids: Vec<_> = home::rows(conn, viewer, before, ceiling)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
    ids.extend(
        local
            .select(notes::id)
            .order(notes::id.desc())
            .limit(PAGE_SIZE + 1)
            .load::<String>(conn)
            .await?,
    );
    // Both candidate reads already checked visibility in this transaction's snapshot.
    notes::table
        .filter(notes::id.eq_any(ids))
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoteRow::as_select())
        .load(conn)
        .await
}

pub async fn feed_as(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
    user: UserRow,
) -> Result<FeedPage, ServerFnError> {
    if before.iter().chain(&ceiling).any(|id| id.len() > 64) {
        return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
    }
    let mut conn = db::connection().await?;
    match kind {
        FeedKind::Home | FeedKind::Social => conn
            .build_transaction()
            .read_only()
            .repeatable_read()
            .run::<_, TransactionError, _>(async |conn| {
                let rows = if kind == FeedKind::Social {
                    social_rows(conn, &user.id, before.as_deref(), ceiling.as_deref()).await?
                } else {
                    home::rows(conn, &user.id, before.as_deref(), ceiling.as_deref()).await?
                };
                Ok(page_from_rows(conn, rows, Some(&user.id), false).await?)
            })
            .await
            .map_err(|err| err.0),
        FeedKind::Local => {
            let query = local_notes(&user.id, ceiling.as_deref());
            page(&mut conn, query, before, Some(&user.id)).await
        }
        FeedKind::Global => conn
            .build_transaction()
            .read_only()
            .repeatable_read()
            .run::<_, TransactionError, _>(async |conn| {
                Ok(page_global(conn, &user.id, before, ceiling.as_deref()).await?)
            })
            .await
            .map_err(|err| err.0),
    }
}

pub(super) async fn page_global(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    before: Option<String>,
    ceiling: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    let rows = page_rows(conn, global::timeline(viewer, ceiling), before).await?;
    page_from_rows(conn, rows, Some(viewer), true).await
}

pub async fn public_preview() -> Result<FeedPage, ServerFnError> {
    let mut conn = db::connection().await?;
    let rows = visible_notes(None)
        .filter(notes::reference_only.eq(false))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            accounts::table
                .filter(accounts::id.eq(notes::author_id))
                .filter(federation_has_rule(accounts::host, "silenced")),
        )))
        .filter(notes::visibility.eq("public"))
        .order(notes::id.desc())
        .limit(6)
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    Ok(FeedPage {
        items: hydrate(&mut conn, rows, None).await?,
        next_cursor: None,
    })
}
