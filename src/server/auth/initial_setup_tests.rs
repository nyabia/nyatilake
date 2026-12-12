use super::*;
use crate::server::schema::site_settings as site;
use diesel_async::AsyncPgConnection;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn first_web_signup_claims_admin_once() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let mut fixture = AsyncPgConnection::establish(&url).await.unwrap();
    let schema = format!("initial_setup_{}", Uuid::new_v4().simple());
    // Schema names are identifiers: PostgreSQL cannot bind them, so the
    // uuid-derived name is formatted into the DDL itself.
    #[expect(
        clippy::disallowed_methods,
        reason = "CREATE SCHEMA takes an identifier, not a bindable value"
    )]
    diesel::sql_query(format!("CREATE SCHEMA {schema}"))
        .execute(&mut fixture)
        .await
        .unwrap();
    let mut url = url::Url::parse(&url).unwrap();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    db::migrate(url.to_string(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(url.as_str()).await.unwrap();
    let mut concurrent = AsyncPgConnection::establish(url.as_str()).await.unwrap();
    let duration = Duration::days(1);
    let signup_state = site::table
        .find(true)
        .select((site::initial_setup, site::registration_open));
    assert_eq!(signup_state.first(&mut conn).await, Ok((true, false)));

    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq("initial_setup_remote"),
            accounts::username.eq("admin"),
            accounts::display_name.eq("Remote"),
            accounts::host.eq("remote.example"),
            accounts::password_hash.eq("!"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let invalid_invitation = register(
        &mut conn,
        "initial_setup_invalid",
        "test-password-hash".into(),
        Some("missing"),
        Admission::Bootstrap,
        None,
        duration,
    )
    .await;
    assert!(matches!(
        invalid_invitation,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: 403,
            ..
        }))
    ));
    assert_eq!(signup_state.first(&mut conn).await, Ok((true, false)));

    let (first, second) = tokio::join!(
        register(
            &mut conn,
            "initial_setup_first",
            "hash".into(),
            None,
            Admission::Bootstrap,
            None,
            duration
        ),
        register(
            &mut concurrent,
            "initial_setup_second",
            "hash".into(),
            None,
            Admission::Bootstrap,
            None,
            duration
        ),
    );
    let ((admin, _), rejection) = match (first, second) {
        (Ok(admin_session), Err(rejection)) | (Err(rejection), Ok(admin_session)) => {
            (admin_session, rejection)
        }
        _ => panic!("exactly one signup must succeed"),
    };
    assert!(admin.is_admin);
    assert!(matches!(
        rejection,
        db::TransactionError(ServerFnError::ServerError { code: 403, .. })
    ));
    assert_eq!(signup_state.first(&mut conn).await, Ok((false, false)));

    diesel::delete(accounts::table.find(admin.id))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(signup_state.first(&mut conn).await, Ok((false, false)));
    diesel::update(site::table.find(true))
        .set(site::registration_open.eq(true))
        .execute(&mut conn)
        .await
        .unwrap();
    let stale = register(
        &mut conn,
        "stale_policy",
        "hash".into(),
        None,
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

    let admission = Admission::open_fixture(&mut conn).await;
    let (member, _) = register(
        &mut conn,
        "initial_setup_member",
        "hash".into(),
        None,
        admission,
        None,
        duration,
    )
    .await
    .unwrap();
    assert!(!member.is_admin);
    drop((conn, concurrent));
    #[expect(
        clippy::disallowed_methods,
        reason = "DROP SCHEMA takes an identifier, not a bindable value"
    )]
    diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&mut fixture)
        .await
        .unwrap();
}
