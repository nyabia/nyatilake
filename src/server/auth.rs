use super::signup_captcha::Admission;
use super::{
    accounts::UserRow,
    db,
    schema::{account_authenticators, accounts, sessions},
};
use crate::contracts::auth::{CaptchaProof, EmailProof};
use crate::models::account::Account;
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, SaltString},
    Argon2, PasswordHasher, PasswordVerifier,
};
use chrono::{Duration, Utc};
use cookie::{Cookie, SameSite};
use diesel::{prelude::*, OptionalExtension};
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::{
    fullstack::{
        http::{header, HeaderMap, HeaderValue},
        FullstackContext,
    },
    prelude::ServerFnError,
};
use sha2::{Digest, Sha256};
use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;
use uuid::Uuid;

mod authenticator;
pub use authenticator::{
    authenticator_enabled, begin_authenticator, disable_authenticator, enable_authenticator,
};

pub(crate) mod email;

pub(super) mod login_budget;
use login_budget::{Key as LoginBudgetKey, Retry as LoginRetry, Stage as LoginStage};

mod password;
pub use password::change_password;
use password::{hash_password, validate_new_password};

pub(crate) mod request;

mod withdrawal;
pub(crate) use withdrawal::withdraw;

const COOKIE_NAME: &str = "nyatilake_session";
static PASSWORD_JOBS: OnceLock<Arc<Semaphore>> = OnceLock::new();

pub fn error(code: u16, message: impl Into<String>) -> ServerFnError {
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

fn require_same_origin(headers: &HeaderMap) -> Result<(), ServerFnError> {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let expected = super::config().public_url.trim_end_matches('/');
    if origin != Some(expected) {
        return Err(error(
            403,
            "이 작업은 서비스의 원래 주소에서 요청해야 합니다.",
        ));
    }
    Ok(())
}

fn session_hash_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(Cookie::split_parse)
        .filter_map(Result::ok)
        .find_map(|cookie| {
            let value = cookie.value();
            (cookie.name() == COOKIE_NAME
                && value.len() == 64
                && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| token_hash(value))
        })
}

pub(super) fn token_hash(token: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(token.as_bytes()))
}

pub async fn current_user_from_headers(
    headers: &HeaderMap,
) -> Result<Option<UserRow>, ServerFnError> {
    let Some(hash) = session_hash_from_headers(headers) else {
        return Ok(None);
    };
    user_from_session_hash(&hash).await
}

fn login_required() -> ServerFnError {
    error(401, "로그인이 필요합니다.")
}

pub(in crate::server) async fn user_from_session_hash(
    session_hash: &str,
) -> Result<Option<UserRow>, ServerFnError> {
    let mut conn = db::connection().await?;
    session_user(&mut conn, session_hash)
        .await
        .map_err(db::internal)
}

async fn session_user(
    conn: &mut diesel_async::AsyncPgConnection,
    session_hash: &str,
) -> QueryResult<Option<UserRow>> {
    let result = sessions::table
        .inner_join(accounts::table)
        .filter(sessions::token_hash.eq(session_hash))
        .filter(sessions::expires_at.gt(Utc::now()))
        .filter(active_local_account())
        .select((
            UserRow::as_select(),
            super::operations::operations_activity_due(accounts::id),
        ))
        .first::<(UserRow, bool)>(conn)
        .await
        .optional()?;
    let Some((user, due)) = result else {
        return Ok(None);
    };
    if due {
        super::operations::touch(conn, &user.id).await?;
    }
    Ok(Some(user))
}

pub(super) fn require_expected_account(
    account_id: &str,
    expected_account_id: Option<&str>,
) -> Result<(), ServerFnError> {
    if expected_account_id.is_some_and(|expected| expected != account_id) {
        return Err(error(
            412,
            "이 작업을 시작한 계정으로 다시 로그인해 주세요.",
        ));
    }
    Ok(())
}

#[diesel::dsl::auto_type]
fn active_local_account() -> _ {
    accounts::host
        .is_null()
        .and(accounts::is_suspended.eq(false))
        .and(accounts::withdrawn_at.is_null())
}

pub fn ensure_local_actor(user: &UserRow) -> Result<(), ServerFnError> {
    if user.host.is_some() || user.is_suspended || user.withdrawn_at.is_some() {
        return Err(error(403, "이 계정은 로컬 작업을 수행할 수 없습니다."));
    }
    Ok(())
}

fn cookie(value: &str, max_age: i64) -> Result<(), ServerFnError> {
    let cookie = Cookie::build((COOKIE_NAME, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(super::config().public_url.starts_with("https://"))
        .max_age(cookie::time::Duration::seconds(max_age))
        .build();
    let value = HeaderValue::from_str(&cookie.to_string()).map_err(db::internal)?;
    let context = FullstackContext::current().ok_or_else(|| error(500, "응답 문맥이 없습니다."))?;
    context.add_response_header(header::SET_COOKIE, value);
    request::private_response(&context);
    Ok(())
}

fn password_matches(stored: &str, password: &str) -> bool {
    if stored.starts_with("$2") {
        return bcrypt::verify(password, stored).unwrap_or(false);
    }
    PasswordHash::new(stored).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

fn invalid_otp() -> ServerFnError {
    error(401, "인증 앱 코드를 확인해 주세요.")
}

fn authenticator_step(secret: &str, code: &str, now: u64) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let secret = totp_rs::Secret::try_from_base32(secret).ok()?;
    let authenticator = totp_rs::Builder::new().with_secret(secret).build().ok()?;
    i64::try_from(authenticator.check(code, now)?).ok()
}

fn invalid_login() -> ServerFnError {
    error(401, "아이디 또는 비밀번호가 올바르지 않습니다.")
}

async fn lock_active_account(
    conn: &mut diesel_async::AsyncPgConnection,
    user: &UserRow,
) -> diesel::QueryResult<bool> {
    accounts::table
        .find(&user.id)
        .filter(active_local_account())
        .filter(accounts::password_hash.eq(&user.password_hash))
        .select(accounts::id)
        .for_update()
        .first::<String>(conn)
        .await
        .optional()
        .map(|id| id.is_some())
}

async fn lock_authenticated_session(
    conn: &mut diesel_async::AsyncPgConnection,
    user: &UserRow,
    session_hash: &str,
) -> Result<(), db::TransactionError> {
    if !lock_active_account(conn, user).await? {
        return Err(login_required().into());
    }

    let session = sessions::table
        .find(session_hash)
        .filter(sessions::account_id.eq(&user.id))
        .filter(sessions::expires_at.gt(Utc::now()))
        .select(sessions::expires_at)
        .for_update()
        .first::<chrono::DateTime<Utc>>(conn)
        .await
        .optional()?;
    session.ok_or_else(login_required)?;
    Ok(())
}

fn password_permit() -> Result<tokio::sync::OwnedSemaphorePermit, ServerFnError> {
    PASSWORD_JOBS
        .get_or_init(|| Arc::new(Semaphore::new(2)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(429, "요청이 많습니다. 잠시 후 다시 시도해 주세요."))
}

async fn issue_session(
    conn: &mut diesel_async::AsyncPgConnection,
    account_id: &str,
    duration: Duration,
) -> diesel::QueryResult<String> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    diesel::insert_into(sessions::table)
        .values((
            sessions::token_hash.eq(token_hash(&token)),
            sessions::account_id.eq(account_id),
            sessions::expires_at.eq(Utc::now() + duration),
        ))
        .execute(conn)
        .await?;
    super::operations::touch(conn, account_id).await?;
    Ok(token)
}

pub(super) async fn revoke_sessions_and_proofs(
    conn: &mut diesel_async::AsyncPgConnection,
    account: &str,
) -> QueryResult<()> {
    diesel::delete(sessions::table.filter(sessions::account_id.eq(account)))
        .execute(conn)
        .await?;
    email::invalidate_account(conn, account).await
}

fn session_duration() -> Duration {
    Duration::days(super::config().session_days)
}

pub async fn login(
    _origin: request::SameOrigin,
    username: String,
    password: String,
    code: Option<String>,
) -> Result<Account, ServerFnError> {
    let username = username.trim();
    if username.len() > 32 {
        return Err(invalid_login());
    }
    let username = username.to_ascii_lowercase();
    if !valid_username(&username) || !(1..=1024).contains(&password.len()) {
        return Err(invalid_login());
    }
    let permit = password_permit().map_err(|_| login_throttled(1))?;

    // Once a password check has been admitted, settle it even if the client disconnects.
    // The database lease releases the slot if the node itself is lost.
    let checked = tokio::spawn(check_login_password(username, password, permit))
        .await
        .map_err(db::internal)??;
    let (user, budget_secret) = match checked {
        PasswordCheck::Verified(user, secret) => (user, secret),
        PasswordCheck::Invalid => return Err(invalid_login()),
        PasswordCheck::Throttled(retry) => return Err(login_throttled(retry.seconds)),
    };

    let duration = session_duration();
    let mut conn = db::connection().await?;
    let result = conn
        .transaction::<LoginResult, db::TransactionError, _>(async |conn| {
            finish_login(
                conn,
                &user,
                &budget_secret,
                code.as_deref(),
                duration,
                || Utc::now().timestamp() as u64,
            )
            .await
        })
        .await
        .map_err(|err| err.0)?;
    drop(conn);

    match result {
        LoginResult::Authenticated(token) => cookie(&token, duration.num_seconds())?,
        LoginResult::InvalidPassword => return Err(invalid_login()),
        LoginResult::OtpRequired => {
            return Err(error(
                crate::contracts::auth::LOGIN_OTP_REQUIRED,
                "인증 앱 코드가 필요합니다.",
            ));
        }
        LoginResult::InvalidOtp => return Err(invalid_otp()),
        LoginResult::Throttled(retry) => {
            notify_login_cooldown(&retry).await;
            return Err(login_throttled(retry.seconds));
        }
    }
    Ok(user.account(false))
}

fn login_throttled(seconds: u32) -> ServerFnError {
    if let Some(context) = FullstackContext::current() {
        if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
            context.add_response_header(header::RETRY_AFTER, value);
        }
    }
    ServerFnError::ServerError {
        code: 429,
        message: "로그인 요청이 잠시 제한됐습니다. 잠시 후 다시 시도해 주세요.".into(),
        details: Some(serde_json::json!({ "retry_after_seconds": seconds })),
    }
}

async fn notify_login_cooldown(retry: &LoginRetry) {
    if retry.new_cooldown {
        super::events::signal_login_limited().await;
    }
}

enum PasswordCheck {
    Verified(Box<UserRow>, Vec<u8>),
    Invalid,
    Throttled(LoginRetry),
}

async fn check_login_password(
    username: String,
    password: String,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<PasswordCheck, ServerFnError> {
    let mut conn = db::connection().await?;
    let secret = login_budget::secret(&mut conn)
        .await
        .map_err(db::internal)?;
    let key = LoginBudgetKey::new(LoginStage::Password, &secret, &username);
    let lease = match key.reserve(&mut conn).await.map_err(db::internal)? {
        Ok(lease) => lease,
        Err(retry) => return Ok(PasswordCheck::Throttled(retry)),
    };
    let user = login_user(&mut conn, &username)
        .await
        .map_err(db::internal)?;
    drop(conn);
    let user = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match user {
            Some(user) => password_matches(&user.password_hash, &password).then_some(user),
            None => {
                let salt = SaltString::generate(&mut OsRng);
                let _ = Argon2::default().hash_password(password.as_bytes(), &salt);
                None
            }
        }
    })
    .await
    .map_err(db::internal)?;
    let mut conn = db::connection().await?;
    let verified = user.is_some();
    let retry = conn
        .transaction::<_, diesel::result::Error, _>(async move |conn| {
            lease.finish(conn, verified).await
        })
        .await
        .map_err(db::internal)?;
    drop(conn);
    if let Some(retry) = retry {
        notify_login_cooldown(&retry).await;
        return Ok(PasswordCheck::Throttled(retry));
    }
    Ok(match user {
        Some(user) => PasswordCheck::Verified(Box::new(user), secret),
        None => PasswordCheck::Invalid,
    })
}

async fn login_user(
    conn: &mut diesel_async::AsyncPgConnection,
    username: &str,
) -> QueryResult<Option<UserRow>> {
    accounts::table
        .filter(accounts::username.eq(username))
        .filter(active_local_account())
        .select(UserRow::as_select())
        .first(conn)
        .await
        .optional()
}

enum LoginResult {
    Authenticated(String),
    InvalidPassword,
    OtpRequired,
    InvalidOtp,
    Throttled(LoginRetry),
}

async fn finish_login(
    conn: &mut diesel_async::AsyncPgConnection,
    user: &UserRow,
    budget_secret: &[u8],
    code: Option<&str>,
    duration: Duration,
    otp_now: impl FnOnce() -> u64,
) -> Result<LoginResult, db::TransactionError> {
    if !lock_active_account(conn, user).await? {
        return Ok(LoginResult::InvalidPassword);
    }
    if let Some(factor) = authenticator::lock_factor(conn, &user.id).await? {
        let Some(code) = code else {
            return Ok(LoginResult::OtpRequired);
        };
        let key = LoginBudgetKey::new(LoginStage::Otp, budget_secret, &user.id);
        let lease = match key.reserve(conn).await? {
            Ok(lease) => lease,
            Err(retry) => return Ok(LoginResult::Throttled(retry)),
        };
        let step = factor.fresh_step(code, otp_now());
        // OTP failures are committed rather than returned as transaction errors. On
        // success the consumed code, reset, and new session commit together.
        if let Some(retry) = lease.finish(conn, step.is_some()).await? {
            return Ok(LoginResult::Throttled(retry));
        }
        let Some(step) = step else {
            return Ok(LoginResult::InvalidOtp);
        };
        authenticator::consume_step(conn, &user.id, step).await?;
    }
    Ok(LoginResult::Authenticated(
        issue_session(conn, &user.id, duration).await?,
    ))
}

pub async fn logout(_origin: request::SameOrigin) -> Result<(), ServerFnError> {
    let context =
        FullstackContext::current().ok_or_else(|| error(500, "요청 문맥을 확인할 수 없습니다."))?;
    let hash = session_hash_from_headers(&context.parts_mut().headers);
    if let Some(hash) = hash {
        let mut conn = db::connection().await?;
        diesel::delete(sessions::table.filter(sessions::token_hash.eq(hash)))
            .execute(&mut conn)
            .await
            .map_err(db::internal)?;
    }
    cookie("", 0)
}

pub fn valid_username(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 32
        && username
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn normalized_signup_username(username: &str) -> Result<String, ServerFnError> {
    let username = username.trim().to_ascii_lowercase();
    if !valid_username(&username) {
        return Err(error(
            400,
            "아이디는 영문 소문자·숫자·밑줄 1~32자여야 합니다.",
        ));
    }
    Ok(username)
}

fn signup_username(username: &str, password: &str) -> Result<String, ServerFnError> {
    let username = normalized_signup_username(username)?;
    validate_new_password(password)?;
    Ok(username)
}

async fn hash_new_password(password: String) -> Result<String, ServerFnError> {
    let permit = password_permit()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash_password(&password)
    })
    .await
    .map_err(db::internal)?
}

fn username_unavailable() -> ServerFnError {
    error(409, "이미 사용 중인 아이디입니다.")
}

async fn insert_account(
    conn: &mut diesel_async::AsyncPgConnection,
    username: &str,
    hash: String,
    is_admin: bool,
) -> Result<UserRow, ServerFnError> {
    let result = diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(Uuid::now_v7().to_string()),
            accounts::username.eq(username),
            accounts::display_name.eq(username),
            accounts::password_hash.eq(hash),
            accounts::is_admin.eq(is_admin),
        ))
        .returning(UserRow::as_returning())
        .get_result::<UserRow>(conn)
        .await;
    match result {
        Ok(user) => Ok(user),
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        )) => Err(username_unavailable()),
        Err(e) => Err(db::internal(e)),
    }
}

pub async fn create_account(
    username: String,
    password: String,
    is_admin: bool,
) -> Result<Account, ServerFnError> {
    let username = signup_username(&username, &password)?;
    let hash = hash_new_password(password).await?;
    let mut conn = db::connection().await?;
    create_with_role(&mut conn, &username, hash, is_admin)
        .await
        .map(|user| user.account(false))
        .map_err(|err| err.0)
}

async fn create_with_role(
    conn: &mut diesel_async::AsyncPgConnection,
    username: &str,
    hash: String,
    is_admin: bool,
) -> Result<UserRow, db::TransactionError> {
    conn.transaction(async |conn| {
        claim_initial_setup(conn).await?;
        Ok(insert_account(conn, username, hash, is_admin).await?)
    })
    .await
}

async fn claim_initial_setup(conn: &mut diesel_async::AsyncPgConnection) -> QueryResult<bool> {
    use super::schema::site_settings as site;
    let updated = diesel::update(site::table.find(true).filter(site::initial_setup))
        .set(site::initial_setup.eq(false))
        .execute(conn)
        .await?;
    Ok(updated == 1)
}

const INVITATION_UNAVAILABLE: &str = "사용할 수 없는 초대 링크입니다.";

fn signup_invitation_hash(invitation: Option<String>) -> Result<Option<String>, ServerFnError> {
    invitation
        .map(|token| {
            super::membership::invitation_hash(&token)
                .ok_or_else(|| error(403, INVITATION_UNAVAILABLE))
        })
        .transpose()
}

async fn signup_bootstrap(invitation_hash: Option<&str>) -> Result<bool, ServerFnError> {
    use super::{membership, schema::site_settings as site};

    let mut conn = db::connection().await?;
    if let Some(hash) = invitation_hash {
        if !membership::available(&mut conn, hash)
            .await
            .map_err(db::internal)?
        {
            return Err(error(403, INVITATION_UNAVAILABLE));
        }
        return Ok(false);
    }
    let (initial, open) = site::table
        .find(true)
        .select((
            site::initial_setup,
            site::registration_open.and(super::operations::operations_capacity_open()),
        ))
        .first::<(bool, bool)>(&mut conn)
        .await
        .map_err(db::internal)?;
    if !initial && !open {
        return Err(registration_closed());
    }
    Ok(initial)
}

pub(crate) async fn signup(
    _origin: request::SameOrigin,
    username: String,
    password: String,
    invitation: Option<String>,
    captcha: Option<CaptchaProof>,
    email_proof: Option<EmailProof>,
) -> Result<Account, ServerFnError> {
    let invitation = signup_invitation_hash(invitation)?;
    let bootstrap = signup_bootstrap(invitation.as_deref()).await?;
    let username = signup_username(&username, &password)?;
    let mut verified_email = if !bootstrap && super::config().signup_email_required {
        Some(email::signup_verification(&username, invitation.as_deref(), email_proof).await?)
    } else {
        None
    };
    let admission = if bootstrap {
        Admission::Bootstrap
    } else if let Some(admission) = verified_email
        .as_mut()
        .and_then(email::SignupVerification::captcha_admission)
    {
        admission
    } else {
        Admission::prepare(captcha).await?
    };
    let hash = hash_new_password(password).await?;
    let mut conn = db::connection().await?;

    let (user, token) = register(
        &mut conn,
        &username,
        hash,
        invitation.as_deref(),
        admission,
        verified_email,
        session_duration(),
    )
    .await
    .map_err(|err| err.0)?;
    cookie(&token, session_duration().num_seconds())?;
    Ok(user.account(false))
}

fn registration_closed() -> ServerFnError {
    error(403, "이 서버는 현재 새 계정 가입을 받지 않습니다.")
}

async fn register(
    conn: &mut diesel_async::AsyncPgConnection,
    username: &str,
    password_hash: String,
    invitation_hash: Option<&str>,
    admission: Admission,
    verified_email: Option<email::SignupVerification>,
    duration: Duration,
) -> Result<(UserRow, String), db::TransactionError> {
    use super::membership;
    conn.transaction(async |conn| {
        let is_admin = matches!(admission, Admission::Bootstrap);
        if is_admin && (invitation_hash.is_some() || !claim_initial_setup(conn).await?) {
            return Err(registration_closed().into());
        }
        if let Some(hash) = invitation_hash {
            if !membership::consume(conn, hash).await? {
                return Err(error(403, INVITATION_UNAVAILABLE).into());
            }
        } else if !is_admin && !super::operations::ordinary_registration_allowed(conn).await? {
            return Err(registration_closed().into());
        }
        if !is_admin {
            admission.confirm(conn).await?;
        }
        let user = insert_account(conn, username, password_hash, is_admin).await?;
        if let Some(verified) = verified_email {
            verified.bind(conn, &user.id).await?;
        }
        let token = issue_session(conn, &user.id, duration).await?;
        Ok((user, token))
    })
    .await
}

#[cfg(test)]
mod initial_setup_tests;

#[cfg(test)]
mod mutation_owner_tests {
    use super::*;

    #[test]
    fn stale_tab_cannot_use_a_different_authenticated_account() {
        let rejection = require_expected_account("new-session", Some("original-owner"));
        assert!(matches!(
            rejection,
            Err(ServerFnError::ServerError { code: 412, .. })
        ));
        assert!(require_expected_account("original-owner", Some("original-owner")).is_ok());
        assert!(require_expected_account("original-owner", None).is_ok());
    }
}

#[cfg(test)]
mod invitation_tests {
    use super::*;
    use crate::server::{membership, schema::signup_invitations as invites};
    use diesel_async::AsyncPgConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn invitation_use_rolls_back_on_duplicate_and_last_use_is_atomic() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        let mut concurrent = AsyncPgConnection::establish(&url).await.unwrap();
        let suffix = &Uuid::new_v4().simple().to_string()[..16];
        let existing = format!("inv_existing_{suffix}");
        let first = format!("inv_first_{suffix}");
        let second = format!("inv_second_{suffix}");
        let id = Uuid::now_v7().to_string();
        let hash = token_hash(&id);
        let duration = Duration::days(1);
        insert_account(&mut conn, &existing, "test-password-hash".into(), false)
            .await
            .unwrap();
        diesel::insert_into(invites::table)
            .values((
                invites::id.eq(&id),
                invites::token_hash.eq(&hash),
                invites::max_uses.eq(1),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let stale = register(
            &mut conn,
            &first,
            "test-password-hash".into(),
            Some(&hash),
            Admission::Open("stale-policy".into()),
            None,
            duration,
        )
        .await;
        assert!(matches!(
            stale,
            Err(db::TransactionError(ServerFnError::ServerError {
                code: 409,
                ..
            }))
        ));
        assert!(membership::available(&mut conn, &hash).await.unwrap());

        let admission = Admission::open_fixture(&mut conn).await;

        let duplicate = register(
            &mut conn,
            &existing,
            "test-password-hash".into(),
            Some(&hash),
            admission,
            None,
            duration,
        )
        .await;
        assert!(matches!(
            duplicate,
            Err(db::TransactionError(ServerFnError::ServerError {
                code: 409,
                ..
            }))
        ));
        assert!(membership::available(&mut conn, &hash).await.unwrap());

        let first_admission = Admission::open_fixture(&mut conn).await;
        let second_admission = Admission::open_fixture(&mut concurrent).await;
        let (a, b) = tokio::join!(
            register(
                &mut conn,
                &first,
                "test-password-hash".into(),
                Some(&hash),
                first_admission,
                None,
                duration
            ),
            register(
                &mut concurrent,
                &second,
                "test-password-hash".into(),
                Some(&hash),
                second_admission,
                None,
                duration
            ),
        );

        assert_ne!(a.is_ok(), b.is_ok());
        let (success, rejected, rejected_name) = if a.is_ok() {
            (a, b, second)
        } else {
            (b, a, first)
        };

        let (member, session) = success.unwrap();

        assert!(matches!(
            rejected,
            Err(db::TransactionError(ServerFnError::ServerError {
                code: 403,
                ..
            }))
        ));
        let admission = Admission::open_fixture(&mut conn).await;
        assert!(matches!(
            register(
                &mut conn,
                &rejected_name,
                "test-password-hash".into(),
                Some(&hash),
                admission,
                None,
                duration
            )
            .await,
            Err(db::TransactionError(ServerFnError::ServerError {
                code: 403,
                ..
            })),
        ));
        assert!(!membership::available(&mut conn, &hash).await.unwrap());

        let count: i32 = invites::table
            .find(&id)
            .select(invites::used_count)
            .first(&mut conn)
            .await
            .unwrap();
        assert_eq!(count, 1);
        let account_id: String = sessions::table
            .find(token_hash(&session))
            .select(sessions::account_id)
            .first(&mut conn)
            .await
            .unwrap();
        assert_eq!(account_id, member.id);
        let rejected_exists: bool = diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(accounts::host.is_null())
                .filter(accounts::username.eq(rejected_name)),
        ))
        .get_result(&mut conn)
        .await
        .unwrap();
        assert!(!rejected_exists);

        diesel::delete(
            accounts::table
                .filter(accounts::host.is_null())
                .filter(accounts::username.eq_any([member.username, existing])),
        )
        .execute(&mut conn)
        .await
        .unwrap();
        diesel::delete(invites::table.find(&id))
            .execute(&mut conn)
            .await
            .unwrap();
    }
}
