mod purge;

use super::peer::Authority;
use crate::models::federation_peers::{valid_prefix, PeerAction, PeerRetirement};
use crate::server::{
    auth::{
        self,
        request::{Admin, AdminMutation},
    },
    db,
};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use url::Url;

diesel::table! {
    federation_retired_peers (authority) {
        authority -> Text,
    }
}
use federation_retired_peers as stopped;

const PEER_LOCK: i64 = 0x7065_6572;

fn target(input: &str, local: &str) -> Result<String, ServerFnError> {
    let invalid = || {
        auth::error(
            400,
            "이 서버를 제외한 원격 서버 주소만 입력해 주세요. 경로와 프로토콜은 빼 주세요.",
        )
    };
    let input = input.trim();
    if !valid_prefix(input) || input.is_empty() || input.ends_with(':') {
        return Err(invalid());
    }
    let remote = Url::parse(&format!("https://{input}")).map_err(|_| invalid())?;
    let local = Url::parse(local).map_err(db::internal)?;
    let host = remote.host_str().ok_or_else(invalid)?;
    if host.ends_with("..")
        || remote.port() == Some(0)
        || local
            .host_str()
            .is_some_and(|ours| ours.trim_end_matches('.') == host.trim_end_matches('.'))
    {
        return Err(invalid());
    }

    let canonical = Authority::from_url(&remote)
        .ok_or_else(invalid)?
        .into_string();
    let raw_host = input
        .strip_suffix(":443")
        .unwrap_or(input)
        .trim_end_matches('.');
    if !canonical.eq_ignore_ascii_case(raw_host) {
        return Err(invalid());
    }
    Ok(canonical)
}

async fn closed(conn: &mut AsyncPgConnection, authority: &str) -> QueryResult<bool> {
    diesel::select(exists(stopped::table.find(authority)))
        .get_result(conn)
        .await
}

// A fetch can finish after Stop. Fence publication, not the network round trip.
pub(in crate::server) async fn lock_open(
    conn: &mut AsyncPgConnection,
    authority: &str,
) -> QueryResult<bool> {
    db::advisory_name_lock_shared(conn, authority, PEER_LOCK).await?;
    Ok(!closed(conn, authority).await?)
}

async fn snapshot(
    conn: &mut AsyncPgConnection,
    authority: String,
) -> Result<PeerRetirement, db::TransactionError> {
    Ok(PeerRetirement {
        closed: closed(conn, &authority).await?,
        counts: purge::preview(conn, &authority).await?,
        authority,
    })
}

pub(crate) async fn inspect(_admin: Admin, input: &str) -> Result<PeerRetirement, ServerFnError> {
    let authority = target(input, &super::origin())?;
    let mut conn = db::connection().await?;
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run::<_, db::TransactionError, _>(async move |conn| snapshot(conn, authority).await)
        .await
        .map_err(|err| err.0)
}

pub(crate) async fn manage(
    admin: AdminMutation,
    input: &str,
    action: PeerAction,
) -> Result<PeerRetirement, ServerFnError> {
    let authority = target(input, &super::origin())?;
    let mut conn = db::connection().await?;
    let operation = match action {
        PeerAction::Stop => "stop",
        PeerAction::Resume => "resume",
        PeerAction::Purge { .. } => "purge",
    };
    let result = apply(&mut conn, authority, action).await?;
    tracing::info!(operator = %admin.user().id, authority = %result.authority, operation, "administrator managed a federation peer");
    Ok(result)
}

async fn apply(
    conn: &mut AsyncPgConnection,
    authority: String,
    action: PeerAction,
) -> Result<PeerRetirement, ServerFnError> {
    match action {
        PeerAction::Purge {
            confirmation,
            expected,
        } => {
            if confirmation != authority {
                return Err(auth::error(400, "삭제할 서버 주소가 일치하지 않습니다."));
            }
            conn.build_transaction()
                .repeatable_read()
                .run::<_, db::TransactionError, _>(async move |conn| {
                    let locked = stopped::table
                        .find(&authority)
                        .for_update()
                        .select(stopped::authority)
                        .first::<String>(conn)
                        .await
                        .optional()?;
                    if locked.is_none() {
                        return Err(
                            auth::error(409, "먼저 이 서버와의 통신을 중단해 주세요.").into()
                        );
                    }
                    if purge::preview(conn, &authority).await? != expected {
                        return Err(auth::error(
                            409,
                            "삭제 대상이 바뀌었습니다. 건수를 다시 확인해 주세요.",
                        )
                        .into());
                    }
                    purge::purge(conn, &authority).await?;
                    snapshot(conn, authority).await
                })
                .await
                .map_err(|err| err.0)
        }
        PeerAction::Stop | PeerAction::Resume => conn
            .transaction::<_, db::TransactionError, _>(async move |conn| {
                db::advisory_name_lock(conn, &authority, PEER_LOCK).await?;
                if action == PeerAction::Stop {
                    diesel::insert_into(stopped::table)
                        .values(stopped::authority.eq(&authority))
                        .on_conflict_do_nothing()
                        .execute(conn)
                        .await?;
                } else {
                    diesel::delete(stopped::table.find(&authority))
                        .execute(conn)
                        .await?;
                }
                snapshot(conn, authority).await
            })
            .await
            .map_err(|err| err.0),
    }
}

#[cfg(test)]
mod tests;
