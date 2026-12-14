use super::{accounts, auth, db, members_page, Admin, AdminMutation};
use crate::{
    models::membership::{MemberAction, MemberDetail, MemberEvent},
    server::schema::sessions,
};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

const RECENT_EVENTS: i64 = 20;

diesel::table! {
    member_actions (id) {
        id -> BigInt,
        target_id -> Text,
        actor_id -> Text,
        action -> Text,
        created_at -> Timestamptz,
    }
}
diesel::allow_tables_to_appear_in_same_query!(member_actions, accounts);

fn missing() -> ServerFnError {
    auth::error(404, "로컬 회원을 찾을 수 없습니다.")
}

pub(crate) async fn detail(_admin: Admin, id: String) -> Result<MemberDetail, ServerFnError> {
    let mut conn = db::connection().await?;
    load_detail(&mut conn, &id).await
}

async fn load_detail(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> Result<MemberDetail, ServerFnError> {
    let account = members_page(conn, None, "", None, Some(id))
        .await?
        .members
        .pop()
        .ok_or_else(missing)?;
    let sessions = sessions::table
        .filter(sessions::account_id.eq(id))
        .filter(sessions::expires_at.gt(Utc::now()))
        .count()
        .get_result(conn)
        .await
        .map_err(db::internal)?;
    let events = member_actions::table
        .inner_join(accounts::table.on(accounts::id.eq(member_actions::actor_id)))
        .filter(member_actions::target_id.eq(id))
        .order(member_actions::id.desc())
        .limit(RECENT_EVENTS)
        .select((
            accounts::username,
            member_actions::action,
            member_actions::created_at,
        ))
        .load::<(String, String, DateTime<Utc>)>(conn)
        .await
        .map_err(db::internal)?;
    let mut history = Vec::with_capacity(events.len());
    for (actor, action, created_at) in events {
        let action = match action.as_str() {
            "suspend" => MemberAction::Suspend,
            "restore" => MemberAction::Restore,
            "sign-out" => MemberAction::SignOut,
            _ => return Err(db::internal("invalid member action")),
        };
        history.push(MemberEvent {
            actor,
            action,
            created_at,
        });
    }
    Ok(MemberDetail {
        account,
        sessions,
        history,
    })
}

pub(crate) async fn manage(
    admin: AdminMutation,
    id: String,
    action: MemberAction,
) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    apply(&mut conn, &admin.user().id, &id, action).await
}

async fn apply(
    conn: &mut AsyncPgConnection,
    actor: &str,
    id: &str,
    action: MemberAction,
) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async move |conn| {
        let (protected, suspended, withdrawn_at) = accounts::table
            .find(id)
            .filter(accounts::host.is_null())
            .select((
                accounts::is_admin,
                accounts::is_suspended,
                accounts::withdrawn_at,
            ))
            .for_update()
            .first::<(bool, bool, Option<DateTime<Utc>>)>(conn)
            .await
            .optional()?
            .ok_or_else(missing)?;
        if withdrawn_at.is_some() {
            return Err(auth::error(409, "탈퇴한 계정은 변경할 수 없습니다.").into());
        }
        if protected || actor == id {
            return Err(auth::error(403, "관리자 계정은 변경할 수 없습니다.").into());
        }
        let event = match (action, suspended) {
            (MemberAction::Suspend, false) => "suspend",
            (MemberAction::Restore, true) => "restore",
            (MemberAction::SignOut, false) => "sign-out",
            _ => {
                return Err(
                    auth::error(409, "계정 상태가 바뀌었습니다. 다시 조회해 주세요.").into(),
                )
            }
        };

        if action != MemberAction::SignOut {
            diesel::update(accounts::table.find(id))
                .set(accounts::is_suspended.eq(action == MemberAction::Suspend))
                .execute(conn)
                .await?;
        }
        if action != MemberAction::Restore {
            auth::revoke_sessions_and_proofs(conn, id).await?;
        }
        diesel::insert_into(member_actions::table)
            .values((
                member_actions::actor_id.eq(actor),
                member_actions::target_id.eq(id),
                member_actions::action.eq(event),
            ))
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
    .map_err(|err| err.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn member_actions_guard_admin_and_remote_accounts_and_revoke_sessions() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let [actor, admin, target, remote] = std::array::from_fn(|_| Uuid::now_v7().to_string());
        for id in [&actor, &admin, &target, &remote] {
            diesel::insert_into(accounts::table)
                .values((
                    accounts::id.eq(id),
                    accounts::username.eq(format!("m{}", &id[24..])),
                    accounts::display_name.eq("member"),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq((id == &remote).then_some("peer.invalid")),
                    accounts::is_admin.eq(id == &actor || id == &admin),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        for id in [&actor, &admin, &remote] {
            assert!(apply(&mut conn, &actor, id, MemberAction::Suspend)
                .await
                .is_err());
        }
        assert!(load_detail(&mut conn, &remote).await.is_err());
        for action in [MemberAction::SignOut, MemberAction::Suspend] {
            diesel::insert_into(sessions::table)
                .values((
                    sessions::account_id.eq(&target),
                    sessions::token_hash.eq(Uuid::new_v4().to_string()),
                    sessions::expires_at.eq(Utc::now() + chrono::Duration::hours(1)),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
            assert_eq!(load_detail(&mut conn, &target).await.unwrap().sessions, 1);
            apply(&mut conn, &actor, &target, action).await.unwrap();
            let detail = load_detail(&mut conn, &target).await.unwrap();
            assert_eq!(detail.sessions, 0);
            assert_eq!(detail.account.is_suspended, action == MemberAction::Suspend);
        }
        assert!(apply(&mut conn, &actor, &target, MemberAction::Suspend)
            .await
            .is_err());
        apply(&mut conn, &actor, &target, MemberAction::Restore)
            .await
            .unwrap();
        let detail = load_detail(&mut conn, &target).await.unwrap();
        assert!(!detail.account.is_suspended);
        assert_eq!(detail.sessions, 0);
        assert_eq!(
            detail
                .history
                .iter()
                .map(|event| event.action)
                .collect::<Vec<_>>(),
            [
                MemberAction::Restore,
                MemberAction::Suspend,
                MemberAction::SignOut
            ]
        );

        diesel::update(accounts::table.find(&target))
            .set((
                accounts::withdrawn_at.eq(Utc::now()),
                accounts::is_suspended.eq(true),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(matches!(
            apply(&mut conn, &actor, &target, MemberAction::Restore).await,
            Err(ServerFnError::ServerError { code: 409, .. })
        ));
        assert!(load_detail(&mut conn, &target).await.is_err());
    }
}
