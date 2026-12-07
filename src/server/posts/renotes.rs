use super::publication;
use crate::models::note::Visibility;
use crate::server::{
    auth,
    db::{self, TransactionError},
    federation::outgoing,
    note_access::{can_view_note_with, visibility_name},
    note_row::NoteRow,
    notifications::write::notify,
    outbox::{emit_event, ensure_outbox_budget},
    schema::notes,
};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use uuid::Uuid;

pub async fn renote(
    target_id: String,
    visibility: Visibility,
    request_id: String,
    replace_id: Option<String>,
) -> Result<String, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    if !matches!(visibility, Visibility::Public | Visibility::Home) {
        return Err(auth::error(
            400,
            "리노트는 공개 또는 홈으로 공유할 수 있습니다.",
        ));
    }
    let request = Uuid::parse_str(&request_id)
        .map_err(|_| auth::error(400, "요청 식별자가 올바르지 않습니다."))?;
    let request = format!("renote-local:{request}");
    let mut conn = db::connection().await?;
    renote_local(
        &mut conn,
        &user.id,
        &target_id,
        visibility,
        &request,
        replace_id.as_deref(),
    )
    .await
    .map_err(|error| error.0)
}

pub(super) async fn lock_renote_pair(
    conn: &mut AsyncPgConnection,
    actor: &str,
    target: &str,
) -> QueryResult<()> {
    db::advisory_name_lock(conn, &format!("{actor}:{target}"), 790331).await
}

pub(super) async fn renote_local(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    target_id: &str,
    visibility: Visibility,
    request: &str,
    replace_id: Option<&str>,
) -> Result<String, TransactionError> {
    conn.transaction(async |conn| {
        // A UUID identifies one intent even when competing requests use different targets.
        db::advisory_name_lock(conn, &format!("{user_id}:{request}"), 790332).await?;
        // Undo takes the share row lock before the pair lock; replacement must do the same.
        let previous = if let Some(id) = replace_id {
            notes::table
                .find(id)
                .filter(notes::author_id.eq(user_id))
                .filter(notes::renote_of.eq(target_id))
                .filter(notes::pure_renote)
                .filter(notes::deleted_at.is_null())
                .for_update()
                .select(NoteRow::as_select())
                .first::<NoteRow>(conn)
                .await
                .optional()?
        } else {
            None
        };
        lock_renote_pair(conn, user_id, target_id).await?;
        let (target_author, target_is_home) = renote_target(conn, user_id, target_id).await?;
        let stored_request = replace_id.map(|id| format!("{request}:{id}"));
        let visibility = if target_is_home {
            Visibility::Home
        } else {
            visibility
        };
        if let Some(id) = replay_renote(
            conn,
            user_id,
            target_id,
            request,
            stored_request.as_deref(),
            visibility,
        )
        .await?
        {
            return Ok(id);
        }

        let active = notes::table
            .filter(notes::author_id.eq(user_id))
            .filter(notes::renote_of.eq(target_id))
            .filter(notes::pure_renote)
            .filter(notes::deleted_at.is_null());
        let visibility = if let Some(expected) = replace_id {
            let previous =
                previous.ok_or_else(|| auth::error(409, "리노트가 이미 변경되었습니다."))?;
            if diesel::select(exists(active.filter(notes::id.ne(expected))))
                .get_result::<bool>(conn)
                .await?
            {
                return Err(
                    auth::error(409, "여러 리노트가 남아 있어 다시 리노트할 수 없습니다.").into(),
                );
            }
            let scope = match previous.visibility.as_str() {
                "public" if !target_is_home => Visibility::Public,
                "public" | "home" => Visibility::Home,
                _ => {
                    return Err(
                        auth::error(409, "이 공개 범위로는 다시 리노트할 수 없습니다.").into(),
                    )
                }
            };
            publication::delete_locked(conn, &previous).await?;
            scope
        } else {
            if let Some(existing) = active
                .order(notes::id.desc())
                .select(notes::id)
                .first::<String>(conn)
                .await
                .optional()?
            {
                return Ok(existing);
            }
            visibility
        };

        publish_renote(
            conn,
            user_id,
            target_id,
            &target_author,
            visibility,
            stored_request.as_deref().unwrap_or(request),
        )
        .await
    })
    .await
}

async fn renote_target(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    target_id: &str,
) -> Result<(String, bool), TransactionError> {
    let (target_author, target_is_home) = notes::table
        .find(target_id)
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(notes::pure_renote.eq(false))
        .select((notes::author_id, notes::visibility.eq("home")))
        .for_share()
        .first::<(String, bool)>(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "공유할 수 있는 글을 찾을 수 없습니다."))?;
    if !can_view_note_with(conn, Some(user_id), target_id).await? {
        return Err(auth::error(404, "공유할 수 있는 글을 찾을 수 없습니다.").into());
    }
    Ok((target_author, target_is_home))
}

async fn replay_renote(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    target_id: &str,
    request: &str,
    repeat_request: Option<&str>,
    visibility: Visibility,
) -> Result<Option<String>, TransactionError> {
    // Keep normal keys compatible and bind repeat keys to the exact predecessor.
    if let Some((id, original, previous, stored_request, deleted)) = notes::table
        .filter(notes::author_id.eq(user_id))
        .filter(
            notes::request_id
                .eq(request)
                .or(notes::request_id.like(format!("{request}:%"))),
        )
        .select((
            notes::id,
            notes::renote_of,
            notes::visibility,
            notes::request_id,
            notes::deleted_at.is_not_null(),
        ))
        .first::<(String, Option<String>, String, String, bool)>(conn)
        .await
        .optional()
        .map_err(db::internal)?
    {
        if deleted
            || original.as_deref() != Some(target_id)
            || stored_request != repeat_request.unwrap_or(request)
            || (repeat_request.is_none() && previous != visibility_name(visibility))
        {
            return Err(auth::error(409, "이 요청 식별자는 이미 사용했습니다.").into());
        }
        return Ok(Some(id));
    }
    Ok(None)
}

async fn publish_renote(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    target_id: &str,
    target_author: &str,
    visibility: Visibility,
    request: &str,
) -> Result<String, TransactionError> {
    ensure_outbox_budget(conn).await?;
    let id = Uuid::now_v7().to_string();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(&id),
            notes::author_id.eq(user_id),
            notes::local_author.eq(true),
            notes::audience_id.eq(user_id),
            notes::text.eq(""),
            notes::visibility.eq(visibility_name(visibility)),
            notes::request_id.eq(request),
            notes::renote_of.eq(target_id),
            notes::pure_renote.eq(true),
        ))
        .execute(conn)
        .await
        .map_err(db::internal)?;
    notify(conn, target_author, user_id, "renote", Some(target_id), "").await?;
    outgoing::enqueue_note_created(conn, &id).await?;
    emit_event(
        conn,
        "note.created",
        &id,
        1,
        json!({"note_id":id,"author_id":user_id,
    "audience_id":user_id,"visibility":visibility_name(visibility),"author_local":true,"pure_renote":true}),
    )
    .await?;

    Ok(id)
}
