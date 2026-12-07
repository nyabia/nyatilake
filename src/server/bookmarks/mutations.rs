use super::*;
use crate::server::{db::TransactionError, outbox, schema::bookmark_undo as undo};

const FOLDER_LIMIT: i64 = 32;
const MEMBERSHIP_LIMIT: i64 = 8;

fn note_id(id: &str) -> Result<(), ServerFnError> {
    if id.is_empty() || id.len() > 64 {
        return Err(auth::error(400, "글 식별자가 올바르지 않습니다."));
    }
    Ok(())
}

fn folder_name(name: &str) -> Result<&str, ServerFnError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
        return Err(auth::error(
            400,
            "폴더 이름은 줄바꿈 없이 1~48자로 입력해 주세요.",
        ));
    }
    Ok(name)
}

async fn changed(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: &str,
) -> Result<(), ServerFnError> {
    outbox::ensure_outbox_budget(conn).await?;
    outbox::emit_event(
        conn,
        "bookmark.changed",
        if note.is_empty() { owner } else { note },
        1,
        serde_json::json!({"account_id": owner, "target_id": note}),
    )
    .await
}

async fn forget_undo(conn: &mut AsyncPgConnection, owner: &str, id: &str) -> QueryResult<()> {
    diesel::delete(undo::table.find(owner).filter(undo::note_id.eq(id)))
        .execute(conn)
        .await?;
    Ok(())
}

async fn save(conn: &mut AsyncPgConnection, owner: &str, id: &str) -> QueryResult<usize> {
    diesel::insert_into(bookmarks::table)
        .values((bookmarks::account_id.eq(owner), bookmarks::note_id.eq(id)))
        .on_conflict_do_nothing()
        .execute(conn)
        .await
}

async fn include(
    conn: &mut AsyncPgConnection,
    owner: &str,
    folder: &str,
    id: &str,
) -> Result<bool, TransactionError> {
    if diesel::select(exists(members::table.find((owner, folder, id))))
        .get_result::<bool>(conn)
        .await?
    {
        return Ok(false);
    }
    if members::table
        .filter(members::account_id.eq(owner))
        .filter(members::note_id.eq(id))
        .count()
        .get_result::<i64>(conn)
        .await?
        >= MEMBERSHIP_LIMIT
    {
        return Err(auth::error(409, "글 하나는 최대 8개 폴더에 담을 수 있습니다.").into());
    }
    save(conn, owner, id).await?;
    diesel::insert_into(members::table)
        .values((
            members::account_id.eq(owner),
            members::folder_id.eq(folder),
            members::note_id.eq(id),
        ))
        .execute(conn)
        .await?;
    forget_undo(conn, owner, id).await?;
    Ok(true)
}

async fn remove(
    conn: &mut AsyncPgConnection,
    owner: &str,
    id: &str,
    offer_undo: bool,
) -> Result<Option<String>, TransactionError> {
    let row = bookmarks::table.find((owner, id));
    let folders = if offer_undo {
        members::table
            .filter(members::account_id.eq(owner))
            .filter(members::note_id.eq(id))
            .select(members::folder_id)
            .load::<String>(conn)
            .await?
    } else {
        Vec::new()
    };
    let saved_id = diesel::delete(row)
        .returning(bookmarks::saved_id)
        .get_result::<String>(conn)
        .await
        .optional()?;
    let Some(saved_id) = saved_id else {
        forget_undo(conn, owner, id).await?;
        return Ok(None);
    };
    changed(conn, owner, id).await?;
    if !offer_undo {
        return Ok(None);
    }

    diesel::delete(undo::table.find(owner))
        .execute(conn)
        .await?;
    // Other accounts' expired receipts carry no authority. Reclaim a bounded batch
    // on removal without waiting for any account that is concurrently restoring.
    let expired = undo::table
        .filter(undo::expires_at.le(diesel::dsl::now))
        .order(undo::expires_at)
        .select(undo::account_id)
        .limit(32)
        .for_update()
        .skip_locked()
        .load::<String>(conn)
        .await?;
    if !expired.is_empty() {
        diesel::delete(undo::table.filter(undo::account_id.eq_any(expired)))
            .execute(conn)
            .await?;
    }
    let token = uuid::Uuid::new_v4().to_string();
    diesel::insert_into(undo::table)
        .values((
            undo::account_id.eq(owner),
            undo::token.eq(&token),
            undo::note_id.eq(id),
            undo::saved_id.eq(saved_id),
            undo::folder_ids.eq(folders),
        ))
        .execute(conn)
        .await?;
    Ok(Some(token))
}

async fn restore(
    conn: &mut AsyncPgConnection,
    owner: &str,
    token: &str,
) -> Result<(), TransactionError> {
    let (id, saved_id, folder_ids) = diesel::delete(
        undo::table
            .find(owner)
            .filter(undo::token.eq(token))
            .filter(undo::expires_at.gt(diesel::dsl::now)),
    )
    .returning((undo::note_id, undo::saved_id, undo::folder_ids))
    .get_result::<(String, String, Vec<String>)>(conn)
    .await
    .optional()?
    .ok_or_else(|| auth::error(409, "되돌릴 시간이 지났거나 북마크가 다시 변경되었습니다."))?;
    require_note(conn, owner, &id).await?;
    diesel::insert_into(bookmarks::table)
        .values((
            bookmarks::account_id.eq(owner),
            bookmarks::note_id.eq(&id),
            bookmarks::saved_id.eq(saved_id),
        ))
        .execute(conn)
        .await?;
    if !folder_ids.is_empty() {
        let surviving = folders::table
            .filter(folders::account_id.eq(owner))
            .filter(folders::id.eq_any(folder_ids))
            .select(folders::id)
            .load::<String>(conn)
            .await?;
        if !surviving.is_empty() {
            let rows = surviving
                .iter()
                .map(|folder| {
                    (
                        members::account_id.eq(owner),
                        members::folder_id.eq(folder),
                        members::note_id.eq(&id),
                    )
                })
                .collect::<Vec<_>>();
            diesel::insert_into(members::table)
                .values(rows)
                .execute(conn)
                .await?;
        }
    }
    changed(conn, owner, &id).await?;
    Ok(())
}

pub(super) async fn apply(
    conn: &mut AsyncPgConnection,
    owner: &str,
    edit: BookmarkEdit,
    offer_undo: bool,
) -> Result<Option<String>, TransactionError> {
    match edit {
        BookmarkEdit::Save {
            note_id: id,
            bookmarked,
        } => {
            note_id(&id)?;
            if !bookmarked {
                return remove(conn, owner, &id, offer_undo).await;
            }
            require_note(conn, owner, &id).await?;
            if save(conn, owner, &id).await? != 0 {
                forget_undo(conn, owner, &id).await?;
                changed(conn, owner, &id).await?;
            }
        }
        BookmarkEdit::Undo { token } => restore(conn, owner, &token).await?,
        BookmarkEdit::Delete { folder_id } => {
            if diesel::delete(folders::table.find((owner, folder_id)))
                .execute(conn)
                .await?
                == 0
            {
                return Err(auth::error(404, "북마크 폴더를 찾을 수 없습니다.").into());
            }
            changed(conn, owner, "").await?;
        }
        BookmarkEdit::Create {
            name,
            note_id: note,
        } => {
            let name = folder_name(&name)?;
            if folders::table
                .filter(folders::account_id.eq(owner))
                .count()
                .get_result::<i64>(conn)
                .await?
                >= FOLDER_LIMIT
            {
                return Err(
                    auth::error(409, "북마크 폴더는 최대 32개까지 만들 수 있습니다.").into(),
                );
            }
            let folder = diesel::insert_into(folders::table)
                .values((folders::account_id.eq(owner), folders::name.eq(name)))
                .on_conflict_do_nothing()
                .returning(folders::id)
                .get_result::<String>(conn)
                .await
                .optional()?
                .ok_or_else(|| auth::error(409, "같은 이름의 북마크 폴더가 이미 있습니다."))?;
            if let Some(id) = &note {
                note_id(id)?;
                require_note(conn, owner, id).await?;
                include(conn, owner, &folder, id).await?;
            }
            changed(conn, owner, note.as_deref().unwrap_or_default()).await?;
        }
        BookmarkEdit::Membership {
            folder_id,
            note_id: id,
            included,
        } => {
            note_id(&id)?;
            require_folder(conn, owner, &folder_id).await?;
            require_note(conn, owner, &id).await?;
            let edited = if included {
                include(conn, owner, &folder_id, &id).await?
            } else {
                forget_undo(conn, owner, &id).await?;
                diesel::delete(members::table.find((owner, &folder_id, &id)))
                    .execute(conn)
                    .await?
                    > 0
            };
            if edited {
                changed(conn, owner, &id).await?;
            }
        }
    }
    Ok(None)
}
