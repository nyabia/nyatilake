use super::{
    accounts, cookie, db, error, issue_session, lock_active_account, password_matches,
    password_permit, private_response, request_headers, require_same_origin, session_duration,
    sessions, token_from_headers, token_hash, user_from_session_hash, UserRow,
};
use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Argon2, PasswordHasher,
};
use chrono::{Duration, Utc};
use diesel::{prelude::*, OptionalExtension};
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

fn login_required() -> ServerFnError {
    error(401, "로그인이 필요합니다.")
}

pub async fn change_password(
    current_password: String,
    new_password: String,
) -> Result<(), ServerFnError> {
    require_same_origin()?;
    let headers = request_headers()?;
    private_response();
    let token = token_from_headers(&headers).ok_or_else(login_required)?;
    let session_hash = token_hash(&token);
    let user = user_from_session_hash(&session_hash)
        .await?
        .ok_or_else(login_required)?;
    validate_new_password(&new_password)?;
    let invalid_password = || error(401, "현재 비밀번호를 확인해 주세요.");
    if current_password.is_empty() || current_password.len() > 1024 {
        return Err(invalid_password());
    }

    let permit = password_permit()?;
    let stored = user.password_hash.clone();
    let new_hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if !password_matches(&stored, &current_password) {
            return Err(invalid_password());
        }
        hash_password(&new_password)
    })
    .await
    .map_err(db::internal)??;

    let mut conn = db::connection().await?;
    let duration = session_duration();
    let new_token = replace_password(&mut conn, &user, &session_hash, new_hash, duration)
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
        if !lock_active_account(conn, user).await? {
            return Err(login_required().into());
        }
        let current_session = sessions::table
            .find(session_hash)
            .filter(sessions::account_id.eq(&user.id))
            .filter(sessions::expires_at.gt(Utc::now()))
            .select(sessions::token_hash)
            .for_update()
            .first::<String>(conn)
            .await
            .optional()?;
        if current_session.is_none() {
            return Err(login_required().into());
        }
        diesel::update(accounts::table.find(&user.id))
            .set(accounts::password_hash.eq(new_hash))
            .execute(conn)
            .await?;
        diesel::delete(sessions::table.filter(sessions::account_id.eq(&user.id)))
            .execute(conn)
            .await?;
        Ok(issue_session(conn, &user.id, duration).await?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::auth::insert_account;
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
