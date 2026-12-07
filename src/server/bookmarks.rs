mod mutations;
#[cfg(test)]
mod tests;

use super::{
    auth, db, feeds,
    note_row::NoteRow,
    posts,
    schema::{bookmark_folders as folders, bookmark_memberships as members, bookmarks, notes},
};
use crate::models::{
    bookmark_folders::{BookmarkEdit, BookmarkFolder},
    feed::FeedPage,
};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn list(before: Option<String>) -> Result<FeedPage, ServerFnError> {
    let owner = auth::require_user().await?.id;
    list_owned(owner, None, before).await
}

async fn read_owner(expected: &str) -> Result<String, ServerFnError> {
    let owner = auth::require_user().await?.id;
    auth::require_expected_account(&owner, Some(expected))?;
    Ok(owner)
}

pub async fn page(
    expected: String,
    folder_id: Option<String>,
    before: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    list_owned(read_owner(&expected).await?, folder_id, before).await
}

async fn list_owned(
    owner: String,
    folder_id: Option<String>,
    before: Option<String>,
) -> Result<FeedPage, ServerFnError> {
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
        .filter(bookmarks::note_id.eq_any(feeds::personal_notes(&owner).select(notes::id)))
        .into_boxed();
    if let Some(id) = &folder_id {
        require_folder(&mut conn, &owner, id).await?;
        query = query.filter(
            bookmarks::note_id.eq_any(
                members::table
                    .filter(members::account_id.eq(&owner))
                    .filter(members::folder_id.eq(id))
                    .select(members::note_id),
            ),
        );
    }
    if let Some(cursor) = before {
        query = query.filter(bookmarks::saved_id.lt(cursor));
    }

    let mut rows = query
        .order(bookmarks::saved_id.desc())
        .limit(feeds::PAGE_SIZE + 1)
        .select((bookmarks::saved_id, NoteRow::as_select()))
        .load::<(String, NoteRow)>(&mut conn)
        .await
        .map_err(db::internal)?;
    let has_more = rows.len() > feeds::PAGE_SIZE as usize;
    rows.truncate(feeds::PAGE_SIZE as usize);
    let next_cursor = has_more.then(|| rows.last().unwrap().0.clone());
    let notes = rows.into_iter().map(|(_, note)| note).collect();
    Ok(FeedPage {
        items: posts::hydration::hydrate(&mut conn, notes, Some(&owner)).await?,
        next_cursor,
    })
}

async fn require_folder(
    conn: &mut AsyncPgConnection,
    owner: &str,
    folder: &str,
) -> Result<(), ServerFnError> {
    if !diesel::select(exists(folders::table.find((owner, folder))))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?
    {
        return Err(auth::error(404, "북마크 폴더를 찾을 수 없습니다."));
    }
    Ok(())
}

async fn require_note(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: &str,
) -> Result<(), ServerFnError> {
    if !diesel::select(exists(
        feeds::personal_notes(owner).filter(notes::id.eq(note)),
    ))
    .get_result::<bool>(conn)
    .await
    .map_err(db::internal)?
    {
        return Err(auth::error(404, "이 글을 찾을 수 없거나 볼 수 없습니다."));
    }
    Ok(())
}

pub async fn folders(
    expected: String,
    note: Option<String>,
) -> Result<Vec<BookmarkFolder>, ServerFnError> {
    let owner = read_owner(&expected).await?;
    let mut conn = db::connection().await?;
    if let Some(id) = &note {
        require_note(&mut conn, &owner, id).await?;
    }
    let selected = exists(
        members::table
            .filter(members::account_id.eq(&owner))
            .filter(members::folder_id.eq(folders::id))
            .filter(members::note_id.nullable().eq(note)),
    );
    let rows = folders::table
        .filter(folders::account_id.eq(&owner))
        .order(folders::name)
        .select((folders::id, folders::name, selected))
        .load::<(String, String, bool)>(&mut conn)
        .await
        .map_err(db::internal)?;
    Ok(rows
        .into_iter()
        .map(|(id, name, contains_note)| BookmarkFolder {
            id,
            name,
            contains_note,
        })
        .collect())
}

pub async fn edit(expected: String, edit: BookmarkEdit) -> Result<Option<String>, ServerFnError> {
    let owner = auth::mutation_user_for(Some(&expected)).await?.id;
    apply(owner, edit, true).await
}

pub async fn set(note_id: String, bookmarked: bool) -> Result<bool, ServerFnError> {
    let owner = auth::mutation_user().await?.id;
    apply(
        owner,
        BookmarkEdit::Save {
            note_id,
            bookmarked,
        },
        false,
    )
    .await?;
    Ok(bookmarked)
}

async fn apply(
    owner: String,
    edit: BookmarkEdit,
    offer_undo: bool,
) -> Result<Option<String>, ServerFnError> {
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            // Serializes limits, membership deltas, legacy saves and undo for this account only.
            db::advisory_name_lock(conn, &owner, 0x626d_6172_6b73).await?;
            mutations::apply(conn, &owner, edit, offer_undo).await
        })
        .await
        .map_err(|e| e.0)
}
