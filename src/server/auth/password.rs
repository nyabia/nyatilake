use super::{
    accounts, authenticator, cookie, db, error, issue_session, lock_authenticated_session,
    password_matches, password_permit, request::MemberMutation, revoke_sessions_and_proofs,
    session_duration, UserRow,
};
use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Argon2, PasswordHasher,
};
use chrono::Duration;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(super) fn validate_new_password(password: &str) -> Result<(), ServerFnError> {
    if password.len() > 1024 || password.chars().count() < 12 {
        return Err(error(
            400,
            "비밀번호는 12자 이상, 1024바이트 이하여야 합니다.",
        ));
    }
    Ok(())
}

pub(super) fn hash_password(password: &str) -> Result<String, ServerFnError> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(db::internal)
}

fn invalid_current_password() -> ServerFnError {
    error(401, "현재 비밀번호를 확인해 주세요.")
}

fn validate_current_password(password: &str) -> Result<(), ServerFnError> {
    if !(1..=1024).contains(&password.len()) {
        return Err(invalid_current_password());
    }
    Ok(())
}

fn check_current_password(stored: &str, password: &str) -> Result<(), ServerFnError> {
    if !password_matches(stored, password) {
        return Err(invalid_current_password());
    }
    Ok(())
}

pub(super) async fn reauthenticate(user: &UserRow, password: String) -> Result<(), ServerFnError> {
    authenticator::record_attempt(&user.id).await?;
    verify_password(user.password_hash.clone(), password).await
}

pub(super) async fn verify_password(
    password_hash: String,
    current_password: String,
) -> Result<(), ServerFnError> {
    validate_current_password(&current_password)?;
    let permit = password_permit()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check_current_password(&password_hash, &current_password)
    })
    .await
    .map_err(db::internal)?
}

pub async fn change_password(
    session: MemberMutation,
    current_password: String,
    new_password: String,
) -> Result<(), ServerFnError> {
    let user = session.user();
    validate_new_password(&new_password)?;
    validate_current_password(&current_password)?;

    let permit = password_permit()?;
    let stored = user.password_hash.clone();
    let new_hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check_current_password(&stored, &current_password)?;
        hash_password(&new_password)
    })
    .await
    .map_err(db::internal)??;

    let mut conn = db::connection().await?;
    let duration = session_duration();
    let new_token = replace_password(&mut conn, user, session.session_hash(), new_hash, duration)
        .await
        .map_err(|err| err.0)?;
    cookie(&new_token, duration.num_seconds())
}

async fn replace_password(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
    session_hash: &str,
    new_hash: String,
    duration: Duration,
) -> Result<String, db::TransactionError> {
    conn.transaction(async |conn| {
        lock_authenticated_session(conn, user, session_hash).await?;
        write_password_and_revoke(conn, &user.id, new_hash).await?;
        Ok(issue_session(conn, &user.id, duration).await?)
    })
    .await
}

pub(super) async fn write_password_and_revoke(
    conn: &mut AsyncPgConnection,
    account: &str,
    new_hash: String,
) -> QueryResult<()> {
    diesel::update(accounts::table.find(account))
        .set(accounts::password_hash.eq(new_hash))
        .execute(conn)
        .await?;
    revoke_sessions_and_proofs(conn, account).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::auth::{insert_account, lock_active_account, sessions, token_hash};
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn password_changes_rotate_sessions_and_reject_a_stale_hash() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        let mut concurrent = AsyncPgConnection::establish(&url).await.unwrap();
        let username = format!("pw_test_{}", &Uuid::new_v4().simple().to_string()[..16]);
        let old_hash = bcrypt::hash("legacy", 4).unwrap();
        let user = insert_account(&mut conn, &username, old_hash, false)
            .await
            .unwrap();
        let duration = Duration::days(1);
        let first = issue_session(&mut conn, &user.id, duration).await.unwrap();
        let second = issue_session(&mut conn, &user.id, duration).await.unwrap();
        let first_hash = token_hash(&first);
        let second_hash = token_hash(&second);
        let new_hashes = [
            hash_password("a new password").unwrap(),
            hash_password("another new password").unwrap(),
        ];

        let (result_a, result_b) = tokio::join!(
            replace_password(
                &mut conn,
                &user,
                &first_hash,
                new_hashes[0].clone(),
                duration
            ),
            replace_password(
                &mut concurrent,
                &user,
                &second_hash,
                new_hashes[1].clone(),
                duration
            ),
        );

        let (new_token, expected_hash, rejected) = match (result_a, result_b) {
            (Ok(token), Err(err)) => (token, &new_hashes[0], err),
            (Err(err), Ok(token)) => (token, &new_hashes[1], err),
            other => panic!("expected exactly one successful password change: {other:?}"),
        };
        assert!(matches!(
            rejected.0,
            ServerFnError::ServerError { code: 401, .. }
        ));
        assert!(!lock_active_account(&mut conn, &user).await.unwrap());
        let stored_hash = accounts::table
            .find(&user.id)
            .select(accounts::password_hash)
            .first::<String>(&mut conn)
            .await
            .unwrap();
        assert_eq!(&stored_hash, expected_hash);
        let active_sessions = sessions::table
            .filter(sessions::account_id.eq(&user.id))
            .select(sessions::token_hash)
            .load::<String>(&mut conn)
            .await
            .unwrap();
        assert_eq!(active_sessions, [token_hash(&new_token)]);
        assert_ne!(new_token, first);
        assert_ne!(new_token, second);

        diesel::delete(accounts::table.find(&user.id))
            .execute(&mut conn)
            .await
            .unwrap();
    }
}
