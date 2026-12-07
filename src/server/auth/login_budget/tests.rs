use super::*;
use crate::server::accounts::UserRow;
use crate::server::auth::{finish_login, insert_account, LoginResult};
use crate::server::schema::{account_authenticators, sessions};
use chrono::{DateTime, Duration, Utc};
use diesel::sql_types::Timestamptz;
use diesel_async::AsyncConnection;
use uuid::Uuid;

struct Fixture {
    schema: String,
    admin: AsyncPgConnection,
    first: AsyncPgConnection,
    second: AsyncPgConnection,
    secret: Vec<u8>,
}

impl Fixture {
    async fn open() -> Self {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let mut admin = AsyncPgConnection::establish(&database).await.unwrap();
        let schema = format!("login_budget_{}", Uuid::new_v4().simple());
        #[expect(
            clippy::disallowed_methods,
            reason = "UUID-derived test schema identifier cannot be bound"
        )]
        diesel::sql_query(format!("CREATE SCHEMA {schema}"))
            .execute(&mut admin)
            .await
            .unwrap();
        let mut database = url::Url::parse(&database).unwrap();
        database
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        db::migrate(database.to_string(), None).await.unwrap();
        let mut first = AsyncPgConnection::establish(database.as_str())
            .await
            .unwrap();
        let second = AsyncPgConnection::establish(database.as_str())
            .await
            .unwrap();
        let secret = secret(&mut first).await.unwrap();
        Self {
            schema,
            admin,
            first,
            second,
            secret,
        }
    }

    async fn close(self) {
        let Self {
            mut admin,
            schema,
            first,
            second,
            ..
        } = self;
        drop((first, second));
        #[expect(
            clippy::disallowed_methods,
            reason = "UUID-derived test schema identifier cannot be bound"
        )]
        diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

async fn fail(conn: &mut AsyncPgConnection, key: &Key) -> Option<Retry> {
    key.reserve(conn)
        .await
        .unwrap()
        .ok()
        .expect("lease available")
        .finish(conn, false)
        .await
        .unwrap()
}

#[derive(QueryableByName)]
struct Deadline {
    #[diesel(sql_type = Timestamptz)]
    window_until: DateTime<Utc>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "Inspect the exact test cooldown across both connections"
)]
async fn deadline(conn: &mut AsyncPgConnection, key: &Key) -> DateTime<Utc> {
    diesel::sql_query("SELECT window_until FROM login_budget_keys WHERE stage = $1 AND digest = $2")
        .bind::<SmallInt, _>(key.stage as i16)
        .bind::<Binary, _>(key.digest.as_slice())
        .get_result::<Deadline>(conn)
        .await
        .unwrap()
        .window_until
}

#[expect(
    clippy::disallowed_methods,
    reason = "Advance a disposable database budget without wall-clock sleeps"
)]
async fn expire(conn: &mut AsyncPgConnection, key: &Key) {
    diesel::sql_query("UPDATE login_budget_keys SET window_until = 'epoch', expires_at = 'epoch' WHERE stage = $1 AND digest = $2")
        .bind::<SmallInt, _>(key.stage as i16)
        .bind::<Binary, _>(key.digest.as_slice())
        .execute(conn).await.unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn login_budget_password_serializes_replicas_and_recovers() {
    let mut fixture = Fixture::open().await;
    let key = Key::new(Stage::Password, &fixture.secret, "replica_login");
    for _ in 0..4 {
        assert!(fail(&mut fixture.first, &key).await.is_none());
    }
    let (one, two) = tokio::join!(
        key.reserve(&mut fixture.first),
        key.reserve(&mut fixture.second)
    );
    let lease = match (one.unwrap(), two.unwrap()) {
        (Ok(lease), Err(retry)) | (Err(retry), Ok(lease)) => {
            assert!(matches!(
                retry,
                Retry {
                    seconds: 1,
                    new_cooldown: false
                }
            ));
            lease
        }
        _ => panic!("exactly one replica must reserve the last slot"),
    };
    let retry = lease.finish(&mut fixture.second, false).await.unwrap();
    assert!(matches!(
        retry,
        Some(Retry {
            seconds: 60,
            new_cooldown: true
        })
    ));
    let ends = deadline(&mut fixture.first, &key).await;
    for conn in [&mut fixture.first, &mut fixture.second] {
        let retry = key
            .reserve(conn)
            .await
            .unwrap()
            .err()
            .expect("cooldown shared");
        assert!((1..=60).contains(&retry.seconds) && !retry.new_cooldown);
        assert_eq!(deadline(conn, &key).await, ends);
    }
    expire(&mut fixture.second, &key).await;
    assert!(fail(&mut fixture.first, &key).await.is_none());
    let correct = key
        .reserve(&mut fixture.first)
        .await
        .unwrap()
        .ok()
        .expect("lease available");
    let pending = key
        .reserve(&mut fixture.second)
        .await
        .unwrap()
        .ok()
        .expect("lease available");
    assert!(correct
        .finish(&mut fixture.first, true)
        .await
        .unwrap()
        .is_none());
    assert!(pending
        .finish(&mut fixture.second, false)
        .await
        .unwrap()
        .is_none());
    for _ in 0..3 {
        assert!(fail(&mut fixture.first, &key).await.is_none());
    }
    assert!(matches!(
        fail(&mut fixture.second, &key).await,
        Some(Retry {
            new_cooldown: true,
            ..
        })
    ));
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn login_budget_expired_leases_and_key_capacity() {
    let mut fixture = Fixture::open().await;
    let abandoned = Key::new(Stage::Password, &fixture.secret, "abandoned_work");
    let stale = abandoned
        .reserve(&mut fixture.first)
        .await
        .unwrap()
        .ok()
        .expect("lease available");
    #[expect(
        clippy::disallowed_methods,
        reason = "Expire the disposable test lease without a timing dependency"
    )]
    diesel::sql_query("UPDATE login_budget_leases SET expires_at = 'epoch' WHERE id = $1")
        .bind::<BigInt, _>(stale.id)
        .execute(&mut fixture.second)
        .await
        .unwrap();
    let fresh = abandoned
        .reserve(&mut fixture.second)
        .await
        .unwrap()
        .ok()
        .expect("lease available after expiry");
    assert!(matches!(
        stale.finish(&mut fixture.first, true).await.unwrap(),
        Some(Retry {
            seconds: 1,
            new_cooldown: false
        })
    ));
    assert!(fresh
        .finish(&mut fixture.second, true)
        .await
        .unwrap()
        .is_none());

    let key = Key {
        stage: Stage::Password,
        digest: [0; 32],
    };
    #[expect(clippy::disallowed_methods, reason = "Fill one test shard without issuing unrelated login attempts")]
    diesel::sql_query("INSERT INTO login_budget_keys (stage, digest, expires_at)
        SELECT 0, set_byte($1, 31, i), clock_timestamp() + interval '1 minute' FROM generate_series(1, 128) i")
        .bind::<Binary, _>(key.digest.as_slice()).execute(&mut fixture.first).await.unwrap();
    assert!(key.reserve(&mut fixture.second).await.unwrap().is_err());
    let existing = Key {
        digest: {
            let mut k = [0; 32];
            k[31] = 1;
            k
        },
        ..key
    };
    assert!(fail(&mut fixture.second, &existing).await.is_none());
    expire(&mut fixture.second, &existing).await;
    assert!(
        fail(&mut fixture.first, &key).await.is_none(),
        "admission reclaims expired keys without a worker"
    );
    expire(&mut fixture.first, &key).await;
    assert_eq!(
        diesel::select(login_budget_cleanup())
            .get_result::<i32>(&mut fixture.second)
            .await
            .unwrap(),
        1
    );
    fixture.close().await;
}

async fn otp_login(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
    secret: &[u8],
    otp: Option<&str>,
) -> LoginResult {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        finish_login(conn, user, secret, otp, Duration::days(1), || OTP_TIME).await
    })
    .await
    .unwrap()
}

const OTP_TIME: u64 = 1_800_000_015;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn login_budget_otp_prompt_failures_recovery_and_replay() {
    let mut fixture = Fixture::open().await;
    let user = insert_account(
        &mut fixture.first,
        "otp_login_fixture",
        "fixture-hash".into(),
        false,
    )
    .await
    .unwrap();
    let key = [17; 20];
    let totp = totp_rs::Builder::new()
        .with_secret(totp_rs::Secret::new_stack(key))
        .build()
        .unwrap();
    diesel::insert_into(account_authenticators::table)
        .values((
            account_authenticators::account_id.eq(&user.id),
            account_authenticators::secret.eq(data_encoding::BASE32_NOPAD.encode(&key)),
        ))
        .execute(&mut fixture.first)
        .await
        .unwrap();
    let code = totp.generate(OTP_TIME).to_string();
    for _ in 0..6 {
        assert!(matches!(
            otp_login(&mut fixture.first, &user, &fixture.secret, None).await,
            LoginResult::OtpRequired
        ));
    }
    for _ in 0..4 {
        assert!(matches!(
            otp_login(&mut fixture.second, &user, &fixture.secret, Some("invalid")).await,
            LoginResult::InvalidOtp
        ));
    }
    assert!(matches!(
        otp_login(&mut fixture.first, &user, &fixture.secret, Some("invalid")).await,
        LoginResult::Throttled(Retry {
            seconds: 60,
            new_cooldown: true
        })
    ));
    assert!(matches!(
        otp_login(
            &mut fixture.second,
            &user,
            &fixture.secret,
            Some(code.as_str())
        )
        .await,
        LoginResult::Throttled(Retry {
            new_cooldown: false,
            ..
        })
    ));
    let password = Key::new(Stage::Password, &fixture.secret, &user.username);
    assert!(fail(&mut fixture.second, &password).await.is_none());
    let key = Key::new(Stage::Otp, &fixture.secret, &user.id);
    expire(&mut fixture.second, &key).await;
    let (one, two) = tokio::join!(
        otp_login(
            &mut fixture.first,
            &user,
            &fixture.secret,
            Some(code.as_str())
        ),
        otp_login(
            &mut fixture.second,
            &user,
            &fixture.secret,
            Some(code.as_str())
        ),
    );
    assert!(matches!(
        (one, two),
        (LoginResult::Authenticated(_), LoginResult::InvalidOtp)
            | (LoginResult::InvalidOtp, LoginResult::Authenticated(_))
    ));
    assert_eq!(
        sessions::table
            .filter(sessions::account_id.eq(&user.id))
            .count()
            .get_result::<i64>(&mut fixture.first)
            .await
            .unwrap(),
        1
    );
    fixture.close().await;
}
