use super::{
    account_authenticators as active, authenticator_step, db, error, invalid_otp,
    lock_authenticated_session, password::reauthenticate, request::MemberMutation, sessions, OsRng,
};
use crate::server::schema::{
    account_authenticator_attempts as attempts, account_authenticator_setups as setups,
};
use argon2::password_hash::rand_core::RngCore;
use chrono::{Duration, Utc};
use diesel::{
    dsl::{case_when, exists},
    prelude::*,
    upsert::excluded,
    OptionalExtension,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

const ATTEMPTS_PER_MINUTE: i32 = 12;

pub async fn authenticator_enabled(account: &str) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    is_enabled(&mut conn, account).await.map_err(db::internal)
}

pub async fn begin_authenticator(
    session: MemberMutation,
    current_password: String,
) -> Result<String, ServerFnError> {
    let user = session.user();
    let session_hash = session.session_hash();
    reauthenticate(user, current_password).await?;
    let mut conn = db::connection().await?;

    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_authenticated_session(conn, user, session_hash).await?;
        if is_enabled(conn, &user.id).await? {
            return Err(already_enabled().into());
        }

        let mut key = [0; 20];
        OsRng.try_fill_bytes(&mut key).map_err(db::internal)?;
        let secret = data_encoding::BASE32_NOPAD.encode(&key);
        let expires_at = Utc::now() + Duration::minutes(10);
        diesel::insert_into(setups::table)
            .values((
                setups::account_id.eq(&user.id),
                setups::session_hash.eq(session_hash),
                setups::secret.eq(&secret),
                setups::expires_at.eq(expires_at),
            ))
            .on_conflict(setups::account_id)
            .do_update()
            .set((
                setups::session_hash.eq(excluded(setups::session_hash)),
                setups::secret.eq(excluded(setups::secret)),
                setups::expires_at.eq(excluded(setups::expires_at)),
            ))
            .execute(conn)
            .await?;
        Ok(secret)
    })
    .await
    .map_err(|err| err.0)
}

pub async fn enable_authenticator(
    session: MemberMutation,
    code: String,
) -> Result<(), ServerFnError> {
    let user = session.user();
    let session_hash = session.session_hash();
    record_attempt(&user.id).await?;
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_authenticated_session(conn, user, session_hash).await?;
        let now = Utc::now();
        let secret = setups::table
            .find(&user.id)
            .filter(setups::session_hash.eq(session_hash))
            .filter(setups::expires_at.gt(now))
            .select(setups::secret)
            .first::<String>(conn)
            .await
            .optional()?
            .ok_or_else(|| error(409, "이 세션에서 인증 앱 설정을 다시 시작해 주세요."))?;
        let step =
            authenticator_step(&secret, &code, now.timestamp() as u64).ok_or_else(invalid_otp)?;

        let inserted = diesel::insert_into(active::table)
            .values((
                active::account_id.eq(&user.id),
                active::secret.eq(secret),
                active::last_step.eq(step),
            ))
            .on_conflict(active::account_id)
            .do_nothing()
            .execute(conn)
            .await?;
        if inserted == 0 {
            return Err(already_enabled().into());
        }
        Ok(finish_change(conn, &user.id, session_hash).await?)
    })
    .await
    .map_err(|err| err.0)
}

pub async fn disable_authenticator(
    session: MemberMutation,
    current_password: String,
    code: String,
) -> Result<(), ServerFnError> {
    let user = session.user();
    let session_hash = session.session_hash();
    reauthenticate(user, current_password).await?;
    let mut conn = db::connection().await?;

    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_authenticated_session(conn, user, session_hash).await?;
        let factor = lock_factor(conn, &user.id)
            .await?
            .ok_or_else(|| error(409, "인증 앱이 설정되어 있지 않습니다."))?;
        factor
            .fresh_step(&code, Utc::now().timestamp() as u64)
            .ok_or_else(invalid_otp)?;

        diesel::delete(active::table.find(&user.id))
            .execute(conn)
            .await?;
        Ok(finish_change(conn, &user.id, session_hash).await?)
    })
    .await
    .map_err(|err| err.0)
}

pub(super) async fn is_enabled(
    conn: &mut AsyncPgConnection,
    account_id: &str,
) -> QueryResult<bool> {
    diesel::select(exists(active::table.find(account_id)))
        .get_result(conn)
        .await
}

pub(super) struct LockedFactor {
    secret: String,
    last_step: Option<i64>,
}

impl LockedFactor {
    pub(super) fn fresh_step(&self, code: &str, now: u64) -> Option<i64> {
        authenticator_step(&self.secret, code, now)
            .filter(|step| self.last_step.is_none_or(|last| last < *step))
    }
}

pub(super) async fn lock_factor(
    conn: &mut AsyncPgConnection,
    account: &str,
) -> QueryResult<Option<LockedFactor>> {
    active::table
        .find(account)
        .select((active::secret, active::last_step))
        .for_update()
        .first::<(String, Option<i64>)>(conn)
        .await
        .optional()
        .map(|factor| factor.map(|(secret, last_step)| LockedFactor { secret, last_step }))
}

pub(super) async fn consume_step(
    conn: &mut AsyncPgConnection,
    account: &str,
    step: i64,
) -> QueryResult<()> {
    diesel::update(active::table.find(account))
        .set(active::last_step.eq(step))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn required_step(
    conn: &mut AsyncPgConnection,
    account: &str,
    code: Option<&str>,
    now: u64,
) -> Result<Option<i64>, db::TransactionError> {
    let Some(factor) = lock_factor(conn, account).await? else {
        return Ok(None);
    };

    let code = code.filter(|code| !code.is_empty()).ok_or_else(|| {
        error(
            crate::contracts::auth::LOGIN_OTP_REQUIRED,
            "인증 앱 코드도 입력해 주세요.",
        )
    })?;
    let step = factor.fresh_step(code, now).ok_or_else(invalid_otp)?;
    Ok(Some(step))
}

fn already_enabled() -> ServerFnError {
    error(409, "이미 인증 앱이 설정되어 있습니다.")
}

async fn finish_change(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    session_hash: &str,
) -> QueryResult<()> {
    diesel::delete(
        sessions::table
            .filter(sessions::account_id.eq(account_id))
            .filter(sessions::token_hash.ne(session_hash)),
    )
    .execute(conn)
    .await?;
    diesel::delete(setups::table.find(account_id))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn record_attempt(account: &str) -> Result<(), ServerFnError> {
    use diesel::query_dsl::methods::FilterDsl;

    // Commit quota before verification so failed credentials do not roll the count back.
    let mut conn = db::connection().await?;
    let now = Utc::now();
    let expired = attempts::resets_at.le(now);
    let counted = diesel::insert_into(attempts::table)
        .values((
            attempts::account_id.eq(account),
            attempts::attempt_count.eq(1),
            attempts::resets_at.eq(now + Duration::minutes(1)),
        ))
        .on_conflict(attempts::account_id)
        .do_update()
        .set((
            attempts::attempt_count.eq(case_when(expired, excluded(attempts::attempt_count))
                .otherwise(attempts::attempt_count + 1)),
            attempts::resets_at
                .eq(case_when(expired, excluded(attempts::resets_at))
                    .otherwise(attempts::resets_at)),
        ))
        .filter(expired.or(attempts::attempt_count.lt(ATTEMPTS_PER_MINUTE)))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    if counted == 0 {
        return Err(error(429, "요청이 많습니다. 잠시 후 다시 시도해 주세요."));
    }
    Ok(())
}
