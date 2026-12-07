pub mod follows;

use super::{
    accounts::UserRow,
    auth, db, notifications, outbox,
    schema::{
        account_follow_policies, accounts, blocks, federation_actors,
        federation_follows as requests_table, follows as follow_rows, mutes,
    },
    sql::federation_has_rule,
};
use crate::models::relationships::{FollowRequest, FollowRequestPage, Relationship};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn follow_approval_required(
    conn: &mut diesel_async::AsyncPgConnection,
    target: &str,
) -> diesel::QueryResult<bool> {
    use super::schema::account_follow_policies as policy;
    diesel::select(exists(
        policy::table.find(target).filter(policy::approval_required),
    ))
    .get_result(conn)
    .await
}

pub async fn get_as(current: &str, target: &str) -> Result<Relationship, ServerFnError> {
    relationship(&mut *db::connection().await?, current, target).await
}

pub async fn relationship(
    conn: &mut diesel_async::AsyncPgConnection,
    current: &str,
    target: &str,
) -> Result<Relationship, ServerFnError> {
    let (following, blocked, blocked_by, muted, follow_pending) = diesel::select((
        exists(follow_rows::table.find((current, target))),
        exists(blocks::table.find((current, target))),
        exists(blocks::table.find((target, current))),
        exists(mutes::table.find((current, target))),
        exists(
            requests_table::table
                .find((current, target))
                .filter(requests_table::state.eq("pending")),
        ),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)?;
    let actor_locked = diesel::select(diesel::dsl::exists(
        federation_actors::table
            .filter(federation_actors::account_id.eq(target))
            .filter(
                federation_actors::raw_json
                    .retrieve_as_object("manuallyApprovesFollowers")
                    .eq(serde_json::Value::Bool(true)),
            ),
    ))
    .get_result::<bool>(conn)
    .await
    .map_err(db::internal)?;
    let policy_locked = diesel::select(exists(
        account_follow_policies::table
            .find(target)
            .filter(account_follow_policies::approval_required),
    ))
    .get_result::<bool>(conn)
    .await
    .map_err(db::internal)?;
    let target_locked = actor_locked || policy_locked;
    Ok(Relationship {
        follow_pending,
        target_locked,
        following,
        blocked,
        blocked_by,
        muted,
    })
}

pub async fn set_as(
    target: String,
    blocked: Option<bool>,
    muted: Option<bool>,
    current: UserRow,
) -> Result<Relationship, ServerFnError> {
    auth::ensure_local_actor(&current)?;
    if target == current.id || target.len() > 64 || (blocked.is_none() && muted.is_none()) {
        return Err(auth::error(400, "관계 변경 요청이 올바르지 않습니다."));
    }
    let mut conn = db::connection().await?;

    (*conn)
        .transaction::<(), db::TransactionError, _>(async |conn| {
            follows::lock_relationship(conn, &current.id, &target).await?;
            outbox::ensure_outbox_budget(conn).await?;

            if let Some(blocked) = blocked {
                if blocked {
                    if super::config().federation_enabled {
                        super::federation::outgoing::enqueue_follow(
                            conn,
                            &current.id,
                            &target,
                            false,
                        )
                        .await?;
                        super::federation::outgoing::follow_response(
                            conn,
                            &target,
                            &current.id,
                            false,
                        )
                        .await?;
                    }
                    diesel::insert_into(blocks::table)
                        .values((
                            blocks::blocker_id.eq(&current.id),
                            blocks::blocked_id.eq(&target),
                        ))
                        .on_conflict_do_nothing()
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                    diesel::delete(
                        follow_rows::table.filter(
                            follow_rows::follower_id
                                .eq(&current.id)
                                .and(follow_rows::followee_id.eq(&target))
                                .or(follow_rows::follower_id
                                    .eq(&target)
                                    .and(follow_rows::followee_id.eq(&current.id))),
                        ),
                    )
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
                    diesel::delete(
                        requests_table::table.filter(
                            requests_table::follower_id
                                .eq(&current.id)
                                .and(requests_table::followee_id.eq(&target))
                                .or(requests_table::follower_id
                                    .eq(&target)
                                    .and(requests_table::followee_id.eq(&current.id))),
                        ),
                    )
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
                } else {
                    diesel::delete(blocks::table.find((&current.id, &target)))
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                }
                outbox::emit_event(
                    conn,
                    "relationship.changed",
                    &target,
                    1,
                    serde_json::json!({"account_id":target,"target_id":current.id}),
                )
                .await?;
            }

            if let Some(muted) = muted {
                if muted {
                    diesel::insert_into(mutes::table)
                        .values((mutes::muter_id.eq(&current.id), mutes::muted_id.eq(&target)))
                        .on_conflict_do_nothing()
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                } else {
                    diesel::delete(mutes::table.find((&current.id, &target)))
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                }
            }
            // A block removes old subscriptions. Unblocking never recreates them.

            outbox::emit_event(
                conn,
                "relationship.changed",
                &current.id,
                1,
                serde_json::json!({"account_id":current.id,"target_id":target}),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|e| e.0)?;

    drop(conn);
    get_as(&current.id, &target).await
}

pub async fn set_locked(locked: bool) -> Result<bool, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            accounts::table
                .find(&user.id)
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await
                .map_err(db::internal)?;
            outbox::ensure_outbox_budget(conn).await?;
            diesel::insert_into(account_follow_policies::table)
                .values((
                    account_follow_policies::account_id.eq(&user.id),
                    account_follow_policies::approval_required.eq(locked),
                    account_follow_policies::public_followers.eq(true),
                ))
                .on_conflict(account_follow_policies::account_id)
                .do_update()
                .set(
                    account_follow_policies::approval_required.eq(diesel::upsert::excluded(
                        account_follow_policies::approval_required,
                    )),
                )
                .execute(conn)
                .await
                .map_err(db::internal)?;
            outbox::emit_event(
                conn,
                "settings.updated",
                &user.id,
                1,
                serde_json::json!({"account_id":user.id}),
            )
            .await?;
            Ok(locked)
        })
        .await
        .map_err(|e| e.0)
}

pub async fn requests(before: Option<String>) -> Result<FollowRequestPage, ServerFnError> {
    let user = auth::require_user().await?;
    let mut conn = db::connection().await?;

    let mut query = requests_table::table
        .inner_join(accounts::table.on(accounts::id.eq(requests_table::follower_id)))
        .filter(requests_table::followee_id.eq(&user.id))
        .filter(requests_table::state.eq("pending"))
        .filter(accounts::is_suspended.eq(false))
        .filter(diesel::dsl::not(federation_has_rule(
            accounts::host,
            "blocked",
        )))
        .into_boxed();

    if let Some(cursor) = before {
        let cursor = uuid::Uuid::parse_str(&cursor)
            .map_err(|_| auth::error(400, "페이지 위치가 올바르지 않습니다."))?;
        query = query.filter(requests_table::request_id.lt(cursor.to_string()));
    }

    let mut rows = query
        .order(requests_table::request_id.desc())
        .limit(31)
        .select((
            requests_table::request_id,
            UserRow::as_select(),
            exists(
                follow_rows::table
                    .filter(follow_rows::follower_id.eq(&user.id))
                    .filter(follow_rows::followee_id.eq(accounts::id)),
            ),
        ))
        .load::<(String, UserRow, bool)>(&mut conn)
        .await
        .map_err(db::internal)?;

    let more = rows.len() > 30;
    rows.truncate(30);
    let next_cursor = if more {
        rows.last().map(|(id, _, _)| id.clone())
    } else {
        None
    };

    let mut items: Vec<FollowRequest> = rows
        .into_iter()
        .map(|(id, user, following)| FollowRequest {
            id,
            account: user.account(following),
        })
        .collect();

    // One batched pass, like the feed: remote avatars through the
    // viewer-checked proxy routes and display-name custom emojis through the
    // account name-icon route, so a request never shows a bare letter where
    // the peer publishes an icon.
    super::emojis::name::apply(&mut conn, items.iter_mut().map(|item| &mut item.account))
        .await
        .map_err(db::internal)?;
    super::federation::actor::apply_remote_avatars(
        &mut conn,
        Some(&user.id),
        items.iter_mut().map(|item| &mut item.account),
    )
    .await;
    Ok(FollowRequestPage { items, next_cursor })
}

pub async fn respond(request_id: String, approve: bool) -> Result<(), ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;

    let request_id = uuid::Uuid::parse_str(&request_id)
        .map_err(|_| auth::error(400, "팔로우 요청 ID가 올바르지 않습니다."))?
        .to_string();

    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            let request = || {
                requests_table::table
                    .filter(requests_table::request_id.eq(&request_id))
                    .filter(requests_table::followee_id.eq(&user.id))
                    .filter(requests_table::state.eq("pending"))
            };

            let Some(follower) = request()
                .select(requests_table::follower_id)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?
            else {
                return Ok(());
            };
            follows::lock_relationship(conn, &user.id, &follower).await?;

            let Some(with_replies) = request()
                .for_update()
                .select(requests_table::with_replies)
                .first::<bool>(conn)
                .await
                .optional()
                .map_err(db::internal)?
            else {
                return Ok(());
            };
            outbox::ensure_outbox_budget(conn).await?;

            let remote = accounts::table
                .find(&follower)
                .select((
                    accounts::host,
                    accounts::is_suspended,
                    federation_has_rule(accounts::host, "blocked"),
                ))
                .first::<(Option<String>, bool, bool)>(conn)
                .await
                .map_err(db::internal)?;

            if approve
                && (remote.1
                    || remote.2
                    || follows::relationship_blocked(conn, &user.id, &follower).await?)
            {
                return Err(auth::error(403, "이 요청을 승인할 수 없습니다.").into());
            }
            super::federation::outgoing::follow_response(conn, &follower, &user.id, approve)
                .await?;

            if approve {
                diesel::insert_into(follow_rows::table)
                    .values((
                        follow_rows::follower_id.eq(&follower),
                        follow_rows::followee_id.eq(&user.id),
                        follow_rows::with_replies.eq(with_replies),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
                notifications::write::notify(conn, &user.id, &follower, "follow", None, "").await?;
                if remote.0.is_none() {
                    notifications::write::welcome_follower(conn, &follower, &user.id).await?;
                }
            }

            if approve && remote.0.is_some() {
                diesel::update(request())
                    .set(requests_table::state.eq("accepted"))
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
            } else {
                diesel::delete(request())
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
            }

            let kind = if approve {
                "follow.changed"
            } else {
                "follow.request"
            };
            outbox::emit_event(
                conn,
                kind,
                &user.id,
                1,
                serde_json::json!({"actor_id":follower,"target_id":user.id}),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|e| e.0)
}
