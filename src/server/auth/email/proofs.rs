use super::{db, error};
use crate::{
    contracts::auth::{EmailProof, EMAIL_CODE_LENGTH},
    server::auth::login_budget,
};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{Duration, Utc};
use diesel::{dsl::case_when, prelude::*, upsert::excluded};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub(super) const PROOF_MINUTES: i64 = 15;
const MAX_TRIES: i16 = 5;

diesel::table! {
    email_identity_challenges (id) {
        id -> Text,
        purpose -> Int2,
        account_id -> Nullable<Text>,
        address -> Nullable<Text>,
        captcha_revision -> Nullable<Text>,
        scope_hash -> Bytea,
        proof_hash -> Bytea,
        expires_at -> Timestamptz,
        tries -> Int2,
    }
}

diesel::table! {
    email_identity_budgets (key) {
        key -> Bytea,
        used -> Int4,
        expires_at -> Timestamptz,
    }
}

use email_identity_budgets as budgets;
use email_identity_challenges as challenges;

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Signup {
        username: &'a str,
        invitation: Option<&'a str>,
    },
    Binding {
        account: &'a str,
        session_hash: &'a str,
    },
    Reset {
        account: &'a str,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Signup = 1,
    Binding = 2,
    Reset = 3,
}

impl<'a> Scope<'a> {
    fn purpose(self) -> Purpose {
        match self {
            Self::Signup { .. } => Purpose::Signup,
            Self::Binding { .. } => Purpose::Binding,
            Self::Reset { .. } => Purpose::Reset,
        }
    }

    fn account(self) -> Option<&'a str> {
        match self {
            Self::Signup { .. } => None,
            Self::Binding { account, .. } | Self::Reset { account } => Some(account),
        }
    }

    fn digest(self, secret: &[u8]) -> [u8; 32] {
        let purpose = [self.purpose() as u8];
        let (owner, context) = match self {
            Self::Signup {
                username,
                invitation,
            } => (username, invitation.unwrap_or_default()),
            Self::Binding {
                account,
                session_hash,
            } => (account, session_hash),
            Self::Reset { account } => (account, ""),
        };
        digest(
            secret,
            &[
                b"email-scope-v1",
                &purpose,
                owner.as_bytes(),
                context.as_bytes(),
            ],
        )
    }
}

fn digest(secret: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key length");
    for field in fields {
        mac.update(&(field.len() as u64).to_be_bytes());
        mac.update(field);
    }
    mac.finalize().into_bytes().into()
}

fn proof_digest(secret: &[u8], scope: &[u8], id: &str, code: &str) -> [u8; 32] {
    digest(
        secret,
        &[b"email-proof-v1", scope, id.as_bytes(), code.as_bytes()],
    )
}

pub(super) fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn new_code() -> Result<String, ServerFnError> {
    let mut bytes = [0; 8];
    OsRng.try_fill_bytes(&mut bytes).map_err(db::internal)?;
    let mut code = data_encoding::BASE32_NOPAD.encode(&bytes);
    code.truncate(EMAIL_CODE_LENGTH);
    Ok(code)
}

fn normalized_code(code: &str) -> Option<String> {
    let code = code.trim();
    (code.len() == EMAIL_CODE_LENGTH
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || (b'2'..=b'7').contains(&byte)))
    .then(|| code.to_ascii_uppercase())
}

async fn reserve(
    conn: &mut AsyncPgConnection,
    key: &[u8],
    limit: i32,
    period: Duration,
) -> QueryResult<bool> {
    use diesel::query_dsl::methods::FilterDsl;

    let now = Utc::now();
    let expired = budgets::expires_at.le(now);
    let updated = diesel::insert_into(budgets::table)
        .values((
            budgets::key.eq(key),
            budgets::used.eq(1),
            budgets::expires_at.eq(now + period),
        ))
        .on_conflict(budgets::key)
        .do_update()
        .set((
            budgets::used
                .eq(case_when(expired, excluded(budgets::used)).otherwise(budgets::used + 1)),
            budgets::expires_at
                .eq(case_when(expired, excluded(budgets::expires_at))
                    .otherwise(budgets::expires_at)),
        ))
        .filter(expired.or(budgets::used.lt(limit)))
        .execute(conn)
        .await?;
    Ok(updated == 1)
}

pub(super) async fn issue(
    conn: &mut AsyncPgConnection,
    id: &str,
    scope: Scope<'_>,
    recipient: &str,
    captcha_revision: Option<&str>,
) -> Result<String, db::TransactionError> {
    let secret = login_budget::secret(conn).await?;
    let address_key = recipient.to_ascii_lowercase();
    let purpose = scope.purpose() as u8;
    let recipient_key = digest(
        &secret,
        &[
            b"email-budget-recipient-v1",
            &[purpose],
            address_key.as_bytes(),
        ],
    );
    let resend_key = digest(
        &secret,
        &[
            b"email-budget-resend-v1",
            &[purpose],
            address_key.as_bytes(),
        ],
    );
    let global_key = digest(&secret, &[b"email-budget-global-v1"]);
    let limited = || {
        error(
            429,
            "메일 발송이 잠시 제한됐습니다. 잠시 후 다시 시도해 주세요.",
        )
    };

    if !reserve(conn, &resend_key, 1, Duration::minutes(1)).await?
        || !reserve(conn, &recipient_key, 5, Duration::hours(1)).await?
    {
        return Err(limited().into());
    }
    if let Scope::Binding { account, .. } = scope {
        let key = digest(&secret, &[b"email-budget-binding-v1", account.as_bytes()]);
        if !reserve(conn, &key, 5, Duration::hours(1)).await? {
            return Err(limited().into());
        }
    }
    if !reserve(conn, &global_key, 24, Duration::minutes(1)).await? {
        return Err(limited().into());
    }

    let code = new_code()?;
    let scope_hash = scope.digest(&secret);
    let proof_hash = proof_digest(&secret, &scope_hash, id, &code);
    diesel::insert_into(challenges::table)
        .values((
            challenges::id.eq(id),
            challenges::purpose.eq(i16::from(purpose)),
            challenges::account_id.eq(scope.account()),
            challenges::address.eq((!matches!(scope, Scope::Reset { .. })).then_some(recipient)),
            challenges::captcha_revision.eq(captcha_revision),
            challenges::scope_hash.eq(scope_hash.as_slice()),
            challenges::proof_hash.eq(proof_hash.as_slice()),
            challenges::expires_at.eq(Utc::now() + Duration::minutes(PROOF_MINUTES)),
        ))
        .execute(conn)
        .await?;
    Ok(code)
}

pub(super) struct Verified {
    id: String,
    pub(super) account: Option<String>,
    pub(super) address: Option<String>,
    pub(super) captcha_revision: Option<String>,
}

pub(super) fn invalid_proof() -> ServerFnError {
    error(
        400,
        "메일 확인 코드가 올바르지 않거나 만료됐습니다. 코드를 확인하거나 새로 받아 주세요.",
    )
}

pub(super) async fn verify(
    purpose: Purpose,
    scope: Option<Scope<'_>>,
    proof: EmailProof,
) -> Result<Verified, ServerFnError> {
    let code = normalized_code(&proof.code).ok_or_else(invalid_proof)?;
    let id = proof.challenge;
    if id.len() != 32 || Uuid::try_parse(&id).is_err() {
        return Err(invalid_proof());
    }
    let mut conn = db::connection().await?;
    verify_on(&mut conn, purpose, scope, id, &code).await
}

async fn verify_on(
    conn: &mut AsyncPgConnection,
    purpose: Purpose,
    scope: Option<Scope<'_>>,
    id: String,
    code: &str,
) -> Result<Verified, ServerFnError> {
    let secret = login_budget::secret(conn).await.map_err(db::internal)?;
    let now = Utc::now();
    let updated = diesel::update(
        challenges::table
            .find(&id)
            .filter(challenges::purpose.eq(purpose as i16))
            .filter(challenges::expires_at.gt(now))
            .filter(challenges::tries.lt(MAX_TRIES)),
    )
    .set(challenges::tries.eq(challenges::tries + 1_i16))
    .returning((
        challenges::account_id,
        challenges::address,
        challenges::captcha_revision,
        challenges::scope_hash,
        challenges::proof_hash,
    ))
    .get_result::<(
        Option<String>,
        Option<String>,
        Option<String>,
        Vec<u8>,
        Vec<u8>,
    )>(conn)
    .await
    .optional()
    .map_err(db::internal)?;
    let (account, address, captcha_revision, stored_scope, stored_proof) =
        updated.ok_or_else(invalid_proof)?;
    let scope = scope
        .or_else(|| account.as_deref().map(|account| Scope::Reset { account }))
        .ok_or_else(invalid_proof)?;
    let expected_scope = scope.digest(&secret);
    let expected_proof = proof_digest(&secret, &expected_scope, &id, code);
    if !bool::from(
        stored_scope.ct_eq(expected_scope.as_slice())
            & stored_proof.ct_eq(expected_proof.as_slice()),
    ) {
        return Err(invalid_proof());
    }
    Ok(Verified {
        id,
        account,
        address,
        captcha_revision,
    })
}

impl Verified {
    pub(super) async fn consume(
        &self,
        conn: &mut AsyncPgConnection,
    ) -> Result<(), db::TransactionError> {
        let count = diesel::delete(
            challenges::table
                .find(&self.id)
                .filter(challenges::expires_at.gt(Utc::now())),
        )
        .execute(conn)
        .await?;
        if count == 0 {
            return Err(invalid_proof().into());
        }
        Ok(())
    }
}

pub(crate) async fn invalidate_account(
    conn: &mut AsyncPgConnection,
    account: &str,
) -> QueryResult<()> {
    diesel::delete(challenges::table.filter(challenges::account_id.eq(account)))
        .execute(conn)
        .await?;
    Ok(())
}

pub(in crate::server::auth) async fn cleanup(conn: &mut AsyncPgConnection) -> QueryResult<()> {
    let now = Utc::now();
    diesel::delete(challenges::table.filter(challenges::expires_at.le(now)))
        .execute(conn)
        .await?;
    diesel::delete(budgets::table.filter(budgets::expires_at.le(now)))
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
