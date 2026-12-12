use super::{
    check_authenticator, db, emails, mail_permit, proofs, recipient, send, Purpose, Scope,
};
use crate::{
    contracts::auth::EmailProof,
    server::auth::{accounts, hash_new_password, password, validate_new_password},
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use tokio::sync::SemaphorePermit;

pub(crate) fn forgot_password(address: String) -> String {
    let id = proofs::new_id();
    if let Ok(permit) = mail_permit() {
        let id = id.clone();
        tokio::spawn(async move {
            // SMTP and account lookup never affect the public response.
            let _ = deliver(&id, &address, permit).await;
        });
    }
    id
}

async fn deliver(
    id: &str,
    input: &str,
    permit: SemaphorePermit<'static>,
) -> Result<(), ServerFnError> {
    let address_key = recipient(input)?.to_ascii_lowercase();
    let mut conn = db::connection().await?;
    let account = emails::table
        .filter(emails::address_key.eq(&address_key))
        .select(emails::account_id)
        .first::<String>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?;
    let Some(account) = account else {
        return Ok(());
    };
    let prepared = conn
        .transaction::<_, db::TransactionError, _>(async |conn| {
            if !lock_recoverable(conn, &account).await? {
                return Ok(None);
            }
            let recipient = emails::table
                .find(&account)
                .filter(emails::address_key.eq(address_key))
                .select(emails::address)
                .first::<String>(conn)
                .await
                .optional()?;
            let Some(recipient) = recipient else {
                return Ok(None);
            };
            let code = proofs::issue(
                conn,
                id,
                Scope::Reset { account: &account },
                &recipient,
                None,
            )
            .await?;
            Ok(Some((recipient, code)))
        })
        .await
        .map_err(|err| err.0)?;
    drop(conn);
    if let Some((recipient, code)) = prepared {
        send(Purpose::Reset, &recipient, &code, permit).await?;
    }
    Ok(())
}

async fn lock_recoverable(conn: &mut AsyncPgConnection, account: &str) -> QueryResult<bool> {
    accounts::table
        .find(account)
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .for_update()
        .first::<String>(conn)
        .await
        .optional()
        .map(|row| row.is_some())
}

pub(crate) async fn reset_password(
    proof: EmailProof,
    new_password: String,
    otp: Option<String>,
) -> Result<(), ServerFnError> {
    if !super::capabilities().enabled {
        return Err(proofs::invalid_proof());
    }
    validate_new_password(&new_password)?;
    let verified = proofs::verify(Purpose::Reset, None, proof).await?;
    let new_hash = hash_new_password(new_password).await?;
    let mut conn = db::connection().await?;
    apply_reset(&mut conn, &verified, new_hash, otp.as_deref(), || {
        chrono::Utc::now().timestamp() as u64
    })
    .await
    .map_err(|err| err.0)
}

pub(super) async fn apply_reset(
    conn: &mut AsyncPgConnection,
    verified: &proofs::Verified,
    new_hash: String,
    otp: Option<&str>,
    otp_now: impl FnOnce() -> u64 + Send,
) -> Result<(), db::TransactionError> {
    let account = verified
        .account
        .as_deref()
        .ok_or_else(proofs::invalid_proof)?;
    conn.transaction(async |conn| {
        if !lock_recoverable(conn, account).await? {
            return Err(proofs::invalid_proof().into());
        }
        verified.consume(conn).await?;
        check_authenticator(conn, account, otp, otp_now()).await?;
        password::write_password_and_revoke(conn, account, new_hash).await?;
        Ok(())
    })
    .await
}
