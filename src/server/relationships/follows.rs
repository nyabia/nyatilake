use super::follow_approval_required;
use crate::models::account::Account;
use crate::server::{
    auth, db::{self, TransactionError}, accounts::UserRow, federation::outgoing,
    notifications::write::{notify, welcome_follower}, outbox::{emit_event, ensure_outbox_budget},
    schema::{accounts, blocks, federation_follows as requests, follows},
};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;

pub async fn relationship_blocked(
    conn: &mut AsyncPgConnection,
    left: &str,
    right: &str,
) -> Result<bool, ServerFnError> {
    diesel::select(exists(
        blocks::table.filter(
            blocks::blocker_id
                .eq(left)
                .and(blocks::blocked_id.eq(right))
                .or(blocks::blocker_id
                    .eq(right)
                    .and(blocks::blocked_id.eq(left))),
        ),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)
}

pub async fn follow(user_id: String, following: bool) -> Result<Account, ServerFnError> {
    follow_as(user_id, following, auth::mutation_user().await?).await
}

pub async fn lock_relationship(
    conn: &mut AsyncPgConnection,
    left: &str,
    right: &str,
) -> Result<(), ServerFnError> {
    let locked = accounts::table
        .filter(accounts::id.eq_any([left, right]))
        .order(accounts::id.asc())
        .for_update()
        .select(accounts::id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?;
    if locked.len() != 2 {
        return Err(auth::error(404, "사용자를 찾을 수 없습니다."));
    }
    Ok(())
}

pub async fn follow_as(
    user_id: String,
    following: bool,
    current: UserRow,
) -> Result<Account, ServerFnError> {
    auth::ensure_local_actor(&current)?;
    if current.id == user_id {
        return Err(auth::error(400, "자신을 팔로우할 수 없습니다."));
    }
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<Account, TransactionError, _>(async move |conn| {
            lock_relationship(conn, &current.id, &user_id).await?;
            let user = accounts::table
                .find(&user_id)
                .filter(accounts::is_suspended.eq(false))
                .select(UserRow::as_select())
                .first::<UserRow>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(404, "사용자를 찾을 수 없습니다."))?;
            if following && relationship_blocked(conn, &current.id, &user_id).await? {
                return Err(auth::error(403, "차단된 관계에서는 팔로우할 수 없습니다.").into());
            }
            ensure_outbox_budget(conn).await?;
            let local = user.host.is_none();
            let existing = || {
                requests::table
                    .find((&current.id, &user_id))
                    .filter(requests::state.eq("pending"))
            };

            if local
                && following
                && !diesel::select(exists(follows::table.find((&current.id, &user_id))))
                    .get_result::<bool>(conn)
                    .await
                    .map_err(db::internal)?
                && (follow_approval_required(conn, &user_id)
                    .await
                    .map_err(db::internal)?
                    || diesel::select(exists(existing()))
                        .get_result::<bool>(conn)
                        .await
                        .map_err(db::internal)?)
            {
                let inserted = diesel::insert_into(requests::table)
                    .values((
                        requests::follower_id.eq(&current.id),
                        requests::followee_id.eq(&user_id),
                        requests::state.eq("pending"),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;

                if inserted > 0 {
                    emit_event(
                        conn,
                        "follow.request",
                        &current.id,
                        1,
                        json!({"actor_id":current.id,"target_id":user_id}),
                    )
                    .await?;
                }
                return Ok(user.account(false));
            }
            let request_changed = if local {
                !following
                    && diesel::delete(existing())
                        .execute(conn)
                        .await
                        .map_err(db::internal)?
                        > 0
            } else {
                outgoing::enqueue_follow(conn, &current.id, &user_id, following)
                    .await?
            };

            let changed = if following && local {
                diesel::insert_into(follows::table)
                    .values((
                        follows::follower_id.eq(&current.id),
                        follows::followee_id.eq(&user_id),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn)
                    .await
                    .map_err(db::internal)?
            } else if !following {
                diesel::delete(follows::table.find((&current.id, &user_id)))
                    .execute(conn)
                    .await
                    .map_err(db::internal)?
            } else {
                0
            };

            if changed > 0 {
                if following {
                    notify(conn, &user_id, &current.id, "follow", None, "").await?;
                    welcome_follower(conn, &current.id, &user_id).await?;
                }
                emit_event(
                    conn,
                    "follow.changed",
                    &current.id,
                    1,
                    json!({"actor_id":current.id,"target_id":user_id,"following":following}),
                )
                .await?;
            }
            if changed == 0 && request_changed {
                emit_event(
                    conn,
                    "follow.request",
                    &current.id,
                    1,
                    json!({"actor_id":current.id,"target_id":user_id}),
                )
                .await?;
            }

            let accepted = diesel::select(exists(follows::table.find((&current.id, &user_id))))
                .get_result::<bool>(conn)
                .await
                .map_err(db::internal)?;
            Ok(user.account(accepted))
        })
        .await
        .map_err(|error| error.0)
}
