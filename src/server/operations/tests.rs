use super::*;
use diesel_async::SimpleAsyncConnection;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn capacity_lifecycle_tracks_activity_health_and_expiry() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let mut owner = AsyncPgConnection::establish(&url).await.unwrap();
    let schema = format!("operations_{}", uuid::Uuid::new_v4().simple());
    #[expect(
        clippy::disallowed_methods,
        reason = "the isolated schema identifier is generated locally"
    )]
    diesel::sql_query(format!("CREATE SCHEMA {schema}"))
        .execute(&mut owner)
        .await
        .unwrap();
    let mut url = url::Url::parse(&url).unwrap();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    db::migrate(url.to_string(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(url.as_str()).await.unwrap();
    let result = conn.transaction::<(), db::TransactionError, _>(async |conn| {
        #[expect(clippy::disallowed_methods, reason = "static PostgreSQL test fixture exercises real lease transitions without sleeps")]
        conn.batch_execute(include_str!("fleet_fixture.sql")).await?;
        assert!(!ordinary_registration_allowed(conn).await?, "manual closure remains authoritative");
        diesel::update(site::table.find(true)).set(site::registration_open.eq(true)).execute(conn).await?;
        assert!(ordinary_registration_allowed(conn).await?, "open after removal");
        Ok(())
    }).await;
    drop(conn);
    #[expect(
        clippy::disallowed_methods,
        reason = "the isolated schema identifier is generated locally"
    )]
    diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&mut owner)
        .await
        .unwrap();
    result.unwrap();
}
