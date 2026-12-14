use super::*;
use crate::server::auth::{
    account_authenticators as factors, accounts, insert_account, issue_session, sessions,
};
use diesel_async::AsyncConnection;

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
        let schema = format!("email_identity_{}", new_id());
        #[expect(
            clippy::disallowed_methods,
            reason = "CREATE SCHEMA takes a generated identifier"
        )]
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
        #[expect(
            clippy::disallowed_methods,
            reason = "DROP SCHEMA takes a generated identifier"
        )]
        diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn email_proofs_bind_purpose_invitation_attempts_expiry_and_replay() {
    let mut fixture = Fixture::open().await;
    let signup = Scope::Signup {
        username: "member",
        invitation: Some("original"),
    };
    let id = new_id();
    let code = fixture
        .first
        .transaction(async |conn| {
            issue(
                conn,
                &id,
                signup,
                "mail@example.test",
                Some("verified-captcha-revision"),
            )
            .await
        })
        .await
        .unwrap();
    let retry = fixture
        .second
        .transaction(async |conn| issue(conn, &new_id(), signup, "MAIL@example.test", None).await)
        .await;
    assert!(matches!(
        retry,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: 429,
            ..
        }))
    ));
    let wrong_invitation = Scope::Signup {
        username: "member",
        invitation: Some("different"),
    };
    assert!(verify_on(
        &mut fixture.second,
        Purpose::Signup,
        Some(wrong_invitation),
        id.clone(),
        &code
    )
    .await
    .is_err());
    assert!(
        verify_on(&mut fixture.second, Purpose::Reset, None, id.clone(), &code)
            .await
            .is_err()
    );
    let a = verify_on(
        &mut fixture.first,
        Purpose::Signup,
        Some(signup),
        id.clone(),
        &code,
    )
    .await
    .unwrap();
    let b = verify_on(
        &mut fixture.second,
        Purpose::Signup,
        Some(signup),
        id.clone(),
        &code,
    )
    .await
    .unwrap();
    let (a, b) = tokio::join!(
        a.consume(&mut fixture.first),
        b.consume(&mut fixture.second)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(
        verify_on(&mut fixture.first, Purpose::Signup, Some(signup), id, &code)
            .await
            .is_err()
    );

    let id = new_id();
    let code = fixture
        .first
        .transaction(async |conn| issue(conn, &id, signup, "another@example.test", None).await)
        .await
        .unwrap();
    let mut wrong = code.clone();
    wrong.replace_range(..1, if code.starts_with('A') { "B" } else { "A" });
    for _ in 0..MAX_TRIES {
        assert!(verify_on(
            &mut fixture.second,
            Purpose::Signup,
            Some(signup),
            id.clone(),
            &wrong
        )
        .await
        .is_err());
    }
    assert!(
        verify_on(&mut fixture.first, Purpose::Signup, Some(signup), id, &code)
            .await
            .is_err()
    );

    let id = new_id();
    let code = fixture
        .first
        .transaction(async |conn| issue(conn, &id, signup, "expired@example.test", None).await)
        .await
        .unwrap();
    diesel::update(challenges::table.find(&id))
        .set(challenges::expires_at.eq(Utc::now() - Duration::minutes(1)))
        .execute(&mut fixture.first)
        .await
        .unwrap();
    assert!(
        verify_on(&mut fixture.first, Purpose::Signup, Some(signup), id, &code)
            .await
            .is_err()
    );
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn email_reset_requires_mfa_revokes_sessions_and_keeps_verified_address() {
    use super::super::{bind, emails, recovery::apply_reset};
    use crate::contracts::auth::LOGIN_OTP_REQUIRED;
    let mut fixture = Fixture::open().await;
    let user = insert_account(
        &mut fixture.first,
        "with_mfa",
        "old-fixture-password".into(),
        false,
    )
    .await
    .unwrap();
    let other = insert_account(
        &mut fixture.first,
        "other_account",
        "unrelated-password".into(),
        false,
    )
    .await
    .unwrap();
    let address = "Member@Example.test";
    bind(&mut fixture.first, &user.id, address).await.unwrap();
    let duplicate = bind(&mut fixture.first, &other.id, "member@example.test").await;
    assert!(matches!(
        duplicate,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: 409,
            ..
        }))
    ));

    for account in [&user.id, &user.id, &other.id] {
        issue_session(&mut fixture.first, account, Duration::days(1))
            .await
            .unwrap();
    }
    let key = [17; 20];
    let totp = totp_rs::Builder::new()
        .with_secret(totp_rs::Secret::new_stack(key))
        .build()
        .unwrap();
    let otp_time = 1_800_000_015;
    let otp = totp.generate(otp_time).to_string();
    let secret = data_encoding::BASE32_NOPAD.encode(&key);
    diesel::insert_into(factors::table)
        .values((
            factors::account_id.eq(&user.id),
            factors::secret.eq(&secret),
        ))
        .execute(&mut fixture.first)
        .await
        .unwrap();

    let id = new_id();
    let scope = Scope::Reset { account: &user.id };
    let code = fixture
        .first
        .transaction(async |conn| issue(conn, &id, scope, address, None).await)
        .await
        .unwrap();
    let verified = verify_on(&mut fixture.first, Purpose::Reset, None, id.clone(), &code)
        .await
        .unwrap();
    let denied = apply_reset(
        &mut fixture.first,
        &verified,
        "new-fixture-password".into(),
        None,
        || otp_time,
    )
    .await;
    assert!(matches!(
        denied,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: LOGIN_OTP_REQUIRED,
            ..
        }))
    ));
    assert_eq!(
        sessions::table
            .filter(sessions::account_id.eq(&user.id))
            .count()
            .get_result::<i64>(&mut fixture.first)
            .await
            .unwrap(),
        2
    );

    let verified = verify_on(&mut fixture.second, Purpose::Reset, None, id.clone(), &code)
        .await
        .unwrap();
    apply_reset(
        &mut fixture.second,
        &verified,
        "new-fixture-password".into(),
        Some(&otp),
        || otp_time,
    )
    .await
    .unwrap();
    assert_eq!(
        accounts::table
            .find(&user.id)
            .select(accounts::password_hash)
            .first::<String>(&mut fixture.first)
            .await
            .unwrap(),
        "new-fixture-password"
    );
    assert_eq!(
        sessions::table
            .select(sessions::account_id)
            .load::<String>(&mut fixture.first)
            .await
            .unwrap(),
        [other.id]
    );
    assert_eq!(
        emails::table
            .find(&user.id)
            .select(emails::address)
            .first::<String>(&mut fixture.first)
            .await
            .unwrap(),
        address
    );
    assert_eq!(
        factors::table
            .find(&user.id)
            .select((factors::secret, factors::last_step))
            .first::<(String, Option<i64>)>(&mut fixture.first)
            .await
            .unwrap(),
        (secret, Some((otp_time / 30) as i64))
    );
    assert!(
        verify_on(&mut fixture.first, Purpose::Reset, None, id, &code)
            .await
            .is_err()
    );
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn withdrawn_account_cannot_redeem_email_reset_or_begin_email_signup() {
    use super::super::{bind, check_signup_username, emails, recovery::apply_reset};
    use crate::server::auth::{normalized_signup_username, token_hash, withdrawal::finalize};

    let mut fixture = Fixture::open().await;
    let conn = &mut fixture.first;
    let user = insert_account(conn, "retired_email", "old-fixture-password".into(), false)
        .await
        .unwrap();
    let address = "retired@example.test";
    bind(conn, &user.id, address).await.unwrap();
    let session = issue_session(conn, &user.id, Duration::days(1))
        .await
        .unwrap();

    let id = new_id();
    let scope = Scope::Reset { account: &user.id };
    let code = conn
        .transaction(async |conn| issue(conn, &id, scope, address, None).await)
        .await
        .unwrap();
    let verified = verify_on(conn, Purpose::Reset, None, id.clone(), &code)
        .await
        .unwrap();
    finalize(conn, &user, &token_hash(&session), None, Utc::now)
        .await
        .unwrap();

    assert!(matches!(
        apply_reset(conn, &verified, "new-password-hash".into(), None, || 0).await,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: 400,
            ..
        }))
    ));
    assert!(verify_on(conn, Purpose::Reset, None, id, &code)
        .await
        .is_err());
    assert_eq!(
        emails::table
            .find(&user.id)
            .count()
            .get_result::<i64>(conn)
            .await
            .unwrap(),
        0
    );
    let alias = normalized_signup_username("RETIRED_Email").unwrap();
    assert!(matches!(
        check_signup_username(conn, &alias).await,
        Err(ServerFnError::ServerError { code: 409, .. })
    ));
    check_signup_username(conn, "new_email_member")
        .await
        .unwrap();
    fixture.close().await;
}
