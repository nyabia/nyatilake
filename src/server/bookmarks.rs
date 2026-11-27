use super::{
    auth,
    db::{self, NoteRow},
    posts,
    schema::{bookmarks, notes},
};
use crate::models::FeedPage;
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn list(before: Option<String>) -> Result<FeedPage, ServerFnError> {
    let owner = auth::require_user().await?.id;
    if before
        .as_deref()
        .is_some_and(|cursor| uuid::Uuid::parse_str(cursor).is_err())
    {
        return Err(auth::error(400, "북마크 목록 위치가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    let mut query = bookmarks::table
        .inner_join(notes::table)
        .filter(bookmarks::account_id.eq(&owner))
        .filter(bookmarks::note_id.eq_any(posts::personal_notes(&owner).select(notes::id)))
        .into_boxed();
    if let Some(cursor) = before {
        query = query.filter(bookmarks::saved_id.lt(cursor));
    }

    let mut rows = query
        .order(bookmarks::saved_id.desc())
        .limit(posts::PAGE_SIZE + 1)
        .select((bookmarks::saved_id, NoteRow::as_select()))
        .load::<(String, NoteRow)>(&mut conn)
        .await
        .map_err(db::internal)?;
    let has_more = rows.len() > posts::PAGE_SIZE as usize;
    rows.truncate(posts::PAGE_SIZE as usize);
    let next_cursor = has_more.then(|| rows.last().unwrap().0.clone());
    let notes = rows.into_iter().map(|(_, note)| note).collect();
    Ok(FeedPage {
        items: posts::hydration::hydrate(&mut conn, notes, Some(&owner)).await?,
        next_cursor,
    })
}

pub async fn set(note_id: String, bookmarked: bool) -> Result<bool, ServerFnError> {
    let owner = auth::mutation_user().await?.id;
    if note_id.is_empty() || note_id.len() > 64 {
        return Err(auth::error(400, "글 식별자가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            let changed = if bookmarked {
                let allowed = diesel::select(exists(
                    posts::personal_notes(&owner).filter(notes::id.eq(&note_id)),
                ))
                .get_result::<bool>(conn)
                .await?;
                if !allowed {
                    return Err(auth::error(404, "이 글을 찾을 수 없거나 볼 수 없습니다.").into());
                }

                diesel::insert_into(bookmarks::table)
                    .values((
                        bookmarks::account_id.eq(&owner),
                        bookmarks::note_id.eq(&note_id),
                    ))
                    .on_conflict((bookmarks::account_id, bookmarks::note_id))
                    .do_nothing()
                    .execute(conn)
                    .await?
            } else {
                diesel::delete(bookmarks::table.find((&owner, &note_id)))
                    .execute(conn)
                    .await?
            };

            if changed > 0 {
                posts::ensure_outbox_budget(conn).await?;
                posts::emit_event(
                    conn,
                    "bookmark.changed",
                    &note_id,
                    1,
                    serde_json::json!({"account_id": owner, "target_id": note_id}),
                )
                .await?;
            }
            Ok(bookmarked)
        })
        .await
        .map_err(|e| e.0)
}
