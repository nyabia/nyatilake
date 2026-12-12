use super::*;
use diesel_async::{AsyncConnection, AsyncPgConnection};
use uuid::Uuid;

diesel::define_sql_function! {
    fn federation_peer_sent(authority: Text, outcome: Text, status: Nullable<diesel::sql_types::Integer>, retry_seconds: diesel::sql_types::Integer) -> Bool;
}
diesel::define_sql_function! {
    fn federation_peer_received(samples: diesel::sql_types::Jsonb) -> BigInt;
}

async fn isolated_connection() -> AsyncPgConnection {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    conn
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn monitoring_history_counts_only_new_observed_outcomes() {
    let mut conn = isolated_connection().await;
    let peer = format!("monitoring-{}.example", Uuid::new_v4().simple());
    let unknown = format!("idle-{peer}");
    assert!(load_peer_history(&mut conn, Some(&unknown), Utc::now())
        .await
        .unwrap()
        .samples
        .is_empty());

    for (outcome, code) in [("success", 202), ("temporary", 503), ("success", 202)] {
        diesel::select(federation_peer_sent(&peer, outcome, Some(code), 0))
            .get_result::<bool>(&mut conn)
            .await
            .unwrap();
    }
    let observed_at = Utc::now();
    let inbound = serde_json::json!([{
        "authority": peer, "success_count": 2, "temporary_count": 0, "rejected_count": 1,
        "last_attempt_at": observed_at, "last_success_at": observed_at,
        "last_result": "rejected", "last_status": 400,
    }]);
    diesel::select(federation_peer_received(inbound))
        .get_result::<i64>(&mut conn)
        .await
        .unwrap();

    let history = load_peer_history(&mut conn, Some(&peer), Utc::now())
        .await
        .unwrap();
    let totals =
        |get: fn(&PeerHour) -> Option<i64>| history.samples.iter().filter_map(get).sum::<i64>();
    assert_eq!(totals(|h| h.outbound), 3);
    assert_eq!(totals(|h| h.outbound_errors), 1);
    assert_eq!(totals(|h| h.inbound), 3);
    assert_eq!(totals(|h| h.inbound_errors), 1);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn monitoring_queue_sample_retains_a_measured_zero_and_deduplicates_slots() {
    use monitoring_queue_samples as s;

    let mut conn = isolated_connection().await;
    let old = Utc::now() - TimeDelta::days(2);
    diesel::insert_into(s::table)
        .values((
            s::slot.eq(old),
            s::observed_at.eq(old),
            s::pending.eq(0),
            s::retrying.eq(0),
            s::leased.eq(0),
            s::failed_last_hour.eq(0),
            s::outbox.eq(0),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let recorded = diesel::select(monitoring_sample_queues(
        Some(0_i64),
        Some(0_i64),
        None::<i64>,
        None::<i64>,
    ))
    .get_result::<bool>(&mut conn)
    .await
    .unwrap();
    assert!(recorded);
    let duplicate = diesel::select(monitoring_sample_queues(
        Some(5_i64),
        Some(5_i64),
        Some(9_i64),
        Some(9_i64),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .unwrap();
    assert!(!duplicate);
    let sample = s::table
        .order(s::slot.desc())
        .select((s::effects_pending, s::deliveries_pending))
        .first::<(Option<i64>, Option<i64>)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(sample, (Some(0), None));
    assert!(s::table
        .find(old)
        .select(s::slot)
        .first::<DateTime<Utc>>(&mut conn)
        .await
        .optional()
        .unwrap()
        .is_none());
}
