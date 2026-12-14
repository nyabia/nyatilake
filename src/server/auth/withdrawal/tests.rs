use super::*;
use crate::{
    contracts::auth::LOGIN_OTP_REQUIRED,
    server::{
        auth::{
            create_with_role, finish_login, insert_account, issue_session, login_user,
            normalized_signup_username, password::verify_password, register, session_user,
            token_hash, Admission, LoginResult,
        },
        membership,
        schema::{media, notes, sessions, signup_invitations as invites, site_settings as site},
    },
};
use chrono::Duration;
use uuid::Uuid;

const PASSWORD: &str = "correct member password";

struct Fixture {
    admin: AsyncPgConnection,
    first: AsyncPgConnection,
    second: AsyncPgConnection,
    schema: String,
}

impl Fixture {
    async fn open() -> Self {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let mut admin = AsyncPgConnection::establish(&url).await.unwrap();
        let schema = format!("account_withdrawal_{}", Uuid::new_v4().simple());
        #[expect(clippy::disallowed_methods, reason = "UUID-derived schema identifier")]
        diesel::sql_query(format!("CREATE SCHEMA {schema}"))
            .execute(&mut admin)
            .await
            .unwrap();

        let mut url = url::Url::parse(&url).unwrap();
        url.query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        db::migrate(url.to_string(), None).await.unwrap();
        let first = AsyncPgConnection::establish(url.as_str()).await.unwrap();
        let second = AsyncPgConnection::establish(url.as_str()).await.unwrap();
        Self {
            admin,
            first,
            second,
            schema,
        }
    }

    async fn close(self) {
        let Self {
            mut admin,
            first,
            second,
            schema,
        } = self;
        drop((first, second));
        #[expect(clippy::disallowed_methods, reason = "UUID-derived schema identifier")]
        diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

async fn member(conn: &mut AsyncPgConnection, username: &str, admin: bool) -> (UserRow, String) {
    let hash = bcrypt::hash(PASSWORD, 4).unwrap();
    let user = insert_account(conn, username, hash, admin).await.unwrap();
    let token = issue_session(conn, &user.id, Duration::days(1))
        .await
        .unwrap();
    (user, token_hash(&token))
}

fn rejected<T>(result: Result<T, ServerFnError>, status: u16) {
    assert!(matches!(
        result,
        Err(ServerFnError::ServerError { code, .. }) if code == status
    ));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn withdrawal_revokes_sessions_tokens_and_mfa_but_keeps_posts_and_attachments() {
    let mut fixture = Fixture::open().await;
    let conn = &mut fixture.first;
    let (user, session) = member(conn, "leaving", false).await;
    let second = token_hash(
        &issue_session(conn, &user.id, Duration::days(1))
            .await
            .unwrap(),
    );
    let (_, unrelated) = member(conn, "staying", false).await;
    assert!(login_user(conn, &user.username).await.unwrap().is_some());
    assert!(session_user(conn, &session).await.unwrap().is_some());

    rejected(check_confirmation(&user, "another_member", true), 412);
    rejected(check_confirmation(&user, "leaving", false), 400);
    rejected(
        verify_password(user.password_hash.clone(), "wrong password".into()).await,
        401,
    );
    verify_password(user.password_hash.clone(), PASSWORD.into())
        .await
        .unwrap();

    let now = chrono::DateTime::from_timestamp(1_800_000_015, 0).unwrap();
    let timestamp = now.timestamp() as u64;
    let key = [17; 20];
    let otp = totp_rs::Builder::new()
        .with_secret(totp_rs::Secret::new_stack(key))
        .build()
        .unwrap();
    let code = otp.generate(timestamp).to_string();
    let replay = otp.generate(timestamp - 30).to_string();

    let secret = data_encoding::BASE32_NOPAD.encode(&key);
    let last_step = super::super::authenticator_step(&secret, &replay, timestamp - 30).unwrap();
    diesel::insert_into(account_authenticators::table)
        .values((
            account_authenticators::account_id.eq(&user.id),
            account_authenticators::secret.eq(secret),
            account_authenticators::last_step.eq(last_step),
        ))
        .execute(conn)
        .await
        .unwrap();
    seed_content_and_token(conn, &user.id).await;

    for (provided, error) in [
        (None, LOGIN_OTP_REQUIRED),
        (Some("wrong"), 401),
        (Some(replay.as_str()), 401),
    ] {
        rejected(
            finalize(conn, &user, &session, provided, || now)
                .await
                .map_err(|err| err.0),
            error,
        );
    }
    assert!(session_user(conn, &session).await.unwrap().is_some());
    finalize(conn, &user, &session, Some(&code), || now)
        .await
        .unwrap();

    for prior in [&session, &second] {
        assert!(session_user(conn, prior).await.unwrap().is_none());
        assert_eq!(
            sessions::table
                .find(prior)
                .count()
                .get_result::<i64>(conn)
                .await
                .unwrap(),
            0
        );
    }
    assert!(session_user(conn, &unrelated).await.unwrap().is_some());
    assert!(login_user(conn, &user.username).await.unwrap().is_none());
    assert!(matches!(
        conn.transaction(async |conn| {
            finish_login(
                conn,
                &user,
                b"unused",
                Some(&code),
                Duration::days(1),
                || timestamp,
            )
            .await
        })
        .await
        .unwrap(),
        LoginResult::InvalidPassword
    ));
    assert!(api_tokens::table
        .find("old_token")
        .select(api_tokens::revoked_at)
        .first::<Option<chrono::DateTime<Utc>>>(conn)
        .await
        .unwrap()
        .is_some());
    assert!(!authenticator::is_enabled(conn, &user.id).await.unwrap());
    assert_eq!(
        notes::table
            .find("kept_note")
            .select((notes::author_id, notes::deleted_at))
            .first::<(String, Option<chrono::DateTime<Utc>>)>(conn)
            .await
            .unwrap(),
        (user.id.clone(), None)
    );
    assert_eq!(
        media::table
            .find("kept_attachment")
            .select((media::owner_id, media::note_id))
            .first::<(String, Option<String>)>(conn)
            .await
            .unwrap(),
        (user.id, Some("kept_note".into()))
    );
    fixture.close().await;
}

async fn seed_content_and_token(conn: &mut AsyncPgConnection, user: &str) {
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("kept_note"),
            notes::author_id.eq(user),
            notes::audience_id.eq(user),
            notes::text.eq("existing post"),
            notes::visibility.eq("public"),
            notes::request_id.eq("kept_note_request"),
        ))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(media::table)
        .values((
            media::id.eq("kept_attachment"),
            media::owner_id.eq(user),
            media::storage_key.eq("kept_attachment_key"),
            media::mime_type.eq("image/webp"),
            media::size_bytes.eq(1_i64),
            media::width.eq(1),
            media::height.eq(1),
            media::note_id.eq("kept_note"),
        ))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(api_tokens::table)
        .values((
            api_tokens::id.eq("old_token"),
            api_tokens::token_hash.eq("old_token_hash"),
            api_tokens::account_id.eq(user),
            api_tokens::scopes.eq("write"),
        ))
        .execute(conn)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn withdrawn_username_is_reserved_for_public_invited_and_cli_creation() {
    let mut fixture = Fixture::open().await;
    let conn = &mut fixture.first;
    let (user, session) = member(conn, "original_name", false).await;
    finalize(conn, &user, &session, None, Utc::now)
        .await
        .unwrap();
    assert!(diesel::delete(accounts::table.find(&user.id))
        .execute(conn)
        .await
        .is_err());
    assert!(diesel::update(accounts::table.find(&user.id))
        .set(accounts::username.eq("renamed_retired_account"))
        .execute(conn)
        .await
        .is_err());
    assert!(diesel::update(accounts::table.find(&user.id))
        .set(accounts::withdrawn_at.eq(None::<chrono::DateTime<Utc>>))
        .execute(conn)
        .await
        .is_err());

    let hash = "test-password-hash";
    let duration = Duration::days(1);
    let duplicate = normalized_signup_username("  ORIGINAL_Name  ").unwrap();
    rejected(
        create_with_role(conn, &duplicate, hash.into(), true)
            .await
            .map_err(|err| err.0),
        409,
    );
    let admin = create_with_role(conn, "different_admin", hash.into(), true)
        .await
        .unwrap();
    assert!(admin.is_admin);
    diesel::update(site::table.find(true))
        .set(site::registration_open.eq(true))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(invites::table)
        .values((
            invites::id.eq("withdrawal_invite"),
            invites::token_hash.eq("withdrawal_invite_hash"),
            invites::max_uses.eq(1),
        ))
        .execute(conn)
        .await
        .unwrap();

    for (invite, available) in [
        (None, "new_public"),
        (Some("withdrawal_invite_hash"), "new_invited"),
    ] {
        let admission = Admission::open_fixture(conn).await;
        rejected(
            register(
                conn,
                &duplicate,
                hash.into(),
                invite,
                admission,
                None,
                duration,
            )
            .await
            .map_err(|err| err.0),
            409,
        );
        if let Some(invite) = invite {
            assert!(membership::available(conn, invite).await.unwrap());
        }
        let admission = Admission::open_fixture(conn).await;
        let (member, session) = register(
            conn,
            available,
            hash.into(),
            invite,
            admission,
            None,
            duration,
        )
        .await
        .unwrap();
        assert_eq!(
            session_user(conn, &token_hash(&session))
                .await
                .unwrap()
                .unwrap()
                .id,
            member.id
        );
    }
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn simultaneous_withdrawals_cannot_remove_the_last_active_admin() {
    let mut fixture = Fixture::open().await;
    let (first, first_session) = member(&mut fixture.first, "first_admin", true).await;
    let (suspended, _) = member(&mut fixture.first, "suspended_admin", true).await;
    diesel::update(accounts::table.find(&suspended.id))
        .set(accounts::is_suspended.eq(true))
        .execute(&mut fixture.first)
        .await
        .unwrap();
    insert_account(&mut fixture.first, "passwordless_admin", "!".into(), true)
        .await
        .unwrap();
    rejected(
        finalize(&mut fixture.first, &first, &first_session, None, Utc::now)
            .await
            .map_err(|err| err.0),
        409,
    );

    let (second, second_session) = member(&mut fixture.second, "second_admin", true).await;
    let (a, b) = tokio::join!(
        finalize(&mut fixture.first, &first, &first_session, None, Utc::now),
        finalize(
            &mut fixture.second,
            &second,
            &second_session,
            None,
            Utc::now
        ),
    );
    let (retained, revoked, failure) = match (a, b) {
        (Ok(()), Err(err)) => (&second_session, &first_session, err),
        (Err(err), Ok(())) => (&first_session, &second_session, err),
        _ => panic!("exactly one administrator may leave"),
    };
    rejected(Err::<(), _>(failure.0), 409);
    assert!(
        session_user(&mut fixture.first, retained)
            .await
            .unwrap()
            .unwrap()
            .is_admin
    );
    assert!(session_user(&mut fixture.first, revoked)
        .await
        .unwrap()
        .is_none());
    fixture.close().await;
}
