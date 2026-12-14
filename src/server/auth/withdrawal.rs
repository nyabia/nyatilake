use super::{
    account_authenticators, accounts, active_local_account, authenticator, cookie, db, email,
    error, lock_authenticated_session, password::reauthenticate, request::MemberMutation,
    revoke_sessions_and_proofs, UserRow,
};
use crate::server::{events::ACCOUNT_WITHDRAWN, outbox, schema::api_tokens};
use chrono::Utc;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

const WITHDRAWAL_LOCK: i64 = 0x4e59_4157_4452_4157;
const DISABLED_PASSWORD: &str = "!";

pub(crate) async fn withdraw(
    session: MemberMutation,
    expected_account: String,
    current_password: String,
    code: Option<String>,
    confirmed: bool,
) -> Result<(), ServerFnError> {
    let user = session.user();
    check_confirmation(user, &expected_account, confirmed)?;
    reauthenticate(user, current_password).await?;

    let mut conn = db::connection().await?;
    finalize(
        &mut conn,
        user,
        session.session_hash(),
        code.as_deref(),
        Utc::now,
    )
    .await
    .map_err(|err| err.0)?;
    cookie("", 0)
}

fn check_confirmation(
    user: &UserRow,
    expected_account: &str,
    confirmed: bool,
) -> Result<(), ServerFnError> {
    super::require_expected_account(&user.username, Some(expected_account))?;
    if !confirmed {
        return Err(error(400, "탈퇴를 확인해 주세요."));
    }
    Ok(())
}

pub(super) async fn finalize(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
    session_hash: &str,
    code: Option<&str>,
    now: impl FnOnce() -> chrono::DateTime<Utc> + Send,
) -> Result<(), db::TransactionError> {
    conn.transaction(async |conn| {
        // Concurrent administrators must not both count one another as the remaining admin.
        db::advisory_lock(conn, WITHDRAWAL_LOCK).await?;
        lock_authenticated_session(conn, user, session_hash).await?;
        let now = now();
        authenticator::required_step(conn, &user.id, code, now.timestamp() as u64).await?;
        ensure_admin_remains(conn, &user.id).await?;

        diesel::update(accounts::table.find(&user.id))
            .set((
                accounts::withdrawn_at.eq(now),
                accounts::password_hash.eq(DISABLED_PASSWORD),
                accounts::is_admin.eq(false),
            ))
            .execute(conn)
            .await?;
        revoke_credentials(conn, &user.id, now).await?;
        outbox::emit_event(
            conn,
            ACCOUNT_WITHDRAWN,
            &user.id,
            1,
            serde_json::json!({"account_id": user.id}),
        )
        .await?;
        Ok(())
    })
    .await
}

async fn ensure_admin_remains(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> Result<(), db::TransactionError> {
    let admin: bool = accounts::table
        .find(id)
        .select(accounts::is_admin)
        .first(conn)
        .await?;
    if !admin {
        return Ok(());
    }

    let other: bool = diesel::select(diesel::dsl::exists(
        accounts::table
            .filter(accounts::id.ne(id))
            .filter(active_local_account())
            .filter(accounts::is_admin)
            .filter(accounts::password_hash.ne(DISABLED_PASSWORD)),
    ))
    .get_result(conn)
    .await?;
    if !other {
        return Err(error(409, "마지막 활성 관리자 계정은 탈퇴할 수 없습니다.").into());
    }
    Ok(())
}

async fn revoke_credentials(
    conn: &mut AsyncPgConnection,
    account: &str,
    now: chrono::DateTime<Utc>,
) -> QueryResult<()> {
    revoke_sessions_and_proofs(conn, account).await?;
    diesel::update(
        api_tokens::table
            .filter(api_tokens::account_id.eq(account))
            .filter(api_tokens::revoked_at.is_null()),
    )
    .set(api_tokens::revoked_at.eq(now))
    .execute(conn)
    .await?;
    diesel::delete(account_authenticators::table.find(account))
        .execute(conn)
        .await?;
    email::delete_verified_email(conn, account).await
}

#[cfg(test)]
mod tests;
