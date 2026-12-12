use super::{
    bind, check_authenticator, db, emails, error, mail_permit, proofs, recipient, send,
    MemberMutation, Purpose, Scope,
};
use crate::{
    contracts::auth::EmailProof,
    server::auth::{authenticator, lock_authenticated_session, require_expected_account},
};
use chrono::Utc;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(crate) async fn begin_binding(
    session: MemberMutation,
    expected_account: String,
    address: String,
) -> Result<String, ServerFnError> {
    let user = session.user();
    require_expected_account(&user.id, Some(&expected_account))?;
    let permit = mail_permit()?;
    let recipient = recipient(&address)?;
    let mut conn = db::connection().await?;
    let scope = Scope::Binding {
        account: &user.id,
        session_hash: session.session_hash(),
    };
    let id = proofs::new_id();
    let code = conn
        .transaction(async |conn| {
            lock_authenticated_session(conn, user, session.session_hash()).await?;
            proofs::issue(conn, &id, scope, recipient, None).await
        })
        .await
        .map_err(|err| err.0)?;
    drop(conn);
    send(Purpose::Binding, recipient, &code, permit).await?;
    Ok(id)
}

pub(crate) async fn finish_binding(
    session: MemberMutation,
    expected_account: String,
    proof: EmailProof,
    password: String,
    otp: Option<String>,
) -> Result<String, ServerFnError> {
    let user = session.user();
    require_expected_account(&user.id, Some(&expected_account))?;
    if !super::capabilities().enabled {
        return Err(error(403, "이 서버에서는 메일을 사용할 수 없습니다."));
    }
    let scope = Scope::Binding {
        account: &user.id,
        session_hash: session.session_hash(),
    };
    let verified = proofs::verify(Purpose::Binding, Some(scope), proof).await?;
    let address = verified
        .address
        .as_deref()
        .ok_or_else(proofs::invalid_proof)?;
    authenticator::record_attempt(&user.id).await?;
    authenticator::verify_password(user.password_hash.clone(), password).await?;

    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_authenticated_session(conn, user, session.session_hash()).await?;
        check_authenticator(
            conn,
            &user.id,
            otp.as_deref(),
            Utc::now().timestamp() as u64,
        )
        .await?;
        verified.consume(conn).await?;
        bind(conn, &user.id, address).await?;
        proofs::invalidate_account(conn, &user.id).await?;
        Ok(())
    })
    .await
    .map_err(|err| err.0)?;
    verified.address.ok_or_else(proofs::invalid_proof)
}

pub(crate) async fn remove_binding(
    session: MemberMutation,
    expected_account: String,
    expected_address: String,
    password: String,
    otp: Option<String>,
) -> Result<(), ServerFnError> {
    let user = session.user();
    require_expected_account(&user.id, Some(&expected_account))?;
    authenticator::record_attempt(&user.id).await?;
    authenticator::verify_password(user.password_hash.clone(), password).await?;

    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_authenticated_session(conn, user, session.session_hash()).await?;
        check_authenticator(
            conn,
            &user.id,
            otp.as_deref(),
            Utc::now().timestamp() as u64,
        )
        .await?;
        let deleted = diesel::delete(
            emails::table
                .find(&user.id)
                .filter(emails::address.eq(&expected_address)),
        )
        .execute(conn)
        .await?;
        if deleted == 0 {
            return Err(error(
                409,
                "연결된 이메일이 바뀌었습니다. 설정을 다시 열어 주세요.",
            )
            .into());
        }
        proofs::invalidate_account(conn, &user.id).await?;
        Ok(())
    })
    .await
    .map_err(|err| err.0)
}
