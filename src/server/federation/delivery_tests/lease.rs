//! Dispatch/execution lease, retry ordering, ACK recovery, and GC behaviour.
use super::fixtures;
use super::*;
use crate::server::schema::{
    federation_deliveries, federation_domain_rules, federation_receipts, federation_suspensions,
};
use clap::Parser;
use diesel::prelude::QueryDsl;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{extract::Path, http::StatusCode, routing::post, Json, Router};
use std::sync::{atomic::AtomicUsize, Arc};
use tokio::sync::{Notify, Semaphore};

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and NYATILAKE_TEST_NATS_URL"]
async fn dispatch_crash_retry_order_and_ack_recovery() {
    let (database, nats) = isolated_endpoints();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let fast_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fast_origin = format!("http://{}", fast_listener.local_addr().unwrap());
    let origins = format!("{origin},{fast_origin}");

    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Semaphore::new(0));
    let fast_done = Arc::new(Notify::new());
    let slow_state = (
        active.clone(),
        peak.clone(),
        started.clone(),
        release.clone(),
    );
    let fast_state = (active.clone(), peak.clone(), fast_done.clone());
    let first_failures = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));

    let app = Router::new()
        .route(
            "/fanout/{peer}",
            post(move |Path(peer): Path<u16>, Json(activity): Json<Value>| {
                let seen = first_failures.clone();
                async move {
                    if peer.is_multiple_of(3)
                        && seen
                            .lock()
                            .unwrap()
                            .insert((peer, activity["id"].as_str().unwrap().to_owned()))
                    {
                        StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        StatusCode::ACCEPTED
                    }
                }
            }),
        )
        .route("/shared/{server}", post(|| async { StatusCode::ACCEPTED }))
        .route(
            "/inbox",
            post(move || {
                let count = count.clone();
                async move {
                    match count.fetch_add(1, Ordering::SeqCst) {
                        0 | 2 => StatusCode::SERVICE_UNAVAILABLE,
                        _ => StatusCode::ACCEPTED,
                    }
                }
            }),
        )
        .route(
            "/slow/{id}",
            post(move || {
                let (active, peak, started, release) = slow_state.clone();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    started.notify_one();
                    release.acquire().await.unwrap().forget();
                    active.fetch_sub(1, Ordering::SeqCst);
                    StatusCode::ACCEPTED
                }
            }),
        )
        .route(
            "/fast",
            post(move || {
                let (active, peak, done) = fast_state.clone();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    active.fetch_sub(1, Ordering::SeqCst);
                    done.notify_one();
                    StatusCode::ACCEPTED
                }
            }),
        );

    let fast_app = app.clone();
    let fast_server = tokio::spawn(async move {
        dioxus::server::axum::serve(fast_listener, fast_app)
            .await
            .unwrap()
    });
    let server =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });

    let mut config = super::super::super::super::config::Config::parse_from([
        "test",
        "--database-url",
        &database,
        "--nats-url",
        &nats,
        "--public-url",
        "https://local.example",
        "--federation-enabled",
        "--federation-test-origins",
        &origins,
    ]);
    config.limits.delivery_concurrency = 5;
    config.validate().unwrap();
    assert!(super::super::super::super::CONFIG.set(config).is_ok());
    db::migrate(database.clone(), None).await.unwrap();
    db::init_pool(&database, 2).await.unwrap();

    let mut conn = db::connection().await.unwrap();
    fixtures::insert_account(
        &mut conn,
        "sender",
        "delivery_test",
        "Delivery test",
        None,
        false,
    )
    .await
    .unwrap();
    for id in ["first", "second", "third"] {
        let payload = serde_json::json!({"id":format!("https://local.example/activities/{id}"),"type":"Delete","actor":"https://local.example/ap/actors/sender","object":"https://local.example/ap/notes/example"});
        fixtures::insert_delivery(&mut conn, id, &format!("{origin}/inbox"), payload)
            .await
            .unwrap();
    }

    // Crash after committing a dispatch claim but before publishing its token.
    fixtures::claim_dispatch_and_die(&mut conn, "first", 1)
        .await
        .unwrap();
    drop(conn);

    let (js, consumer) = queue().await.unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 0); // successors stay blocked
    let mut conn = db::connection().await.unwrap();
    fixtures::expire_dispatch_lease(&mut conn, "first")
        .await
        .unwrap();
    drop(conn);
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);

    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(token.id, "first");
    assert_eq!(token.generation, 2);
    assert!(claim(&fixtures::token("first", 1)).await.unwrap().is_none());
    assert!(claim(&token).await.unwrap().is_some());
    assert!(claim(&token).await.unwrap().is_none()); // live execution lease

    // Recover a worker that died after claiming but before its HTTP request.
    let mut conn = db::connection().await.unwrap();
    fixtures::expire_execution_lease(&mut conn, "first")
        .await
        .unwrap();
    drop(conn);

    let client = network::client(&crate::server::config().federation_test_origins).unwrap();
    let fixture_host = origin.strip_prefix("http://").unwrap();
    let mut policy_conn = db::connection().await.unwrap();
    diesel::insert_into(federation_domain_rules::table)
        .values((
            federation_domain_rules::rule.eq("blocked"),
            federation_domain_rules::host.eq(fixture_host),
        ))
        .execute(&mut policy_conn)
        .await
        .unwrap();
    assert!(client.get(format!("{origin}/inbox")).send().await.is_err());
    diesel::delete(
        federation_domain_rules::table
            .filter(federation_domain_rules::rule.eq("blocked"))
            .filter(federation_domain_rules::host.eq(fixture_host)),
    )
    .execute(&mut policy_conn)
    .await
    .unwrap();
    diesel::insert_into(federation_suspensions::table)
        .values((
            federation_suspensions::host.eq(fixture_host),
            federation_suspensions::reason.eq("manuallySuspended"),
        ))
        .execute(&mut policy_conn)
        .await
        .unwrap();
    assert!(client.get(format!("{origin}/inbox")).send().await.is_ok());
    assert!(client.post(format!("{origin}/inbox")).send().await.is_err());
    diesel::delete(
        federation_suspensions::table.filter(federation_suspensions::host.eq(fixture_host)),
    )
    .execute(&mut policy_conn)
    .await
    .unwrap();
    drop(policy_conn);

    let job = claim(&token).await.unwrap().unwrap();
    execute(&client, &job).await.unwrap(); // HTTP 503, durable delayed retry
    message.double_ack().await.unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 0);

    let mut conn = db::connection().await.unwrap();
    fixtures::set_next_attempt_now(&mut conn, "first")
        .await
        .unwrap();
    fixtures::advance_peer_clock(&mut conn, fixture_host)
        .await
        .unwrap();
    drop(conn);
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);

    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    let job = claim(&token).await.unwrap().unwrap();
    execute(&client, &job).await.unwrap(); // HTTP 202 and DB result committed

    // Force redelivery instead of waiting 90s: model losing the ACK after commit.
    message
        .ack_with(jetstream::AckKind::Nak(Some(Duration::from_millis(10))))
        .await
        .unwrap();
    let duplicate = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&duplicate.payload).unwrap();
    assert!(claim(&token).await.unwrap().is_none());
    duplicate.double_ack().await.unwrap();
    assert_eq!(calls.as_ref().load(Ordering::SeqCst), 2); // no HTTP replay after saved result

    // Terminal failure is a durable dead letter and releases the next ordered job.
    let mut conn = db::connection().await.unwrap();
    fixtures::set_attempt_count(&mut conn, "second", 15)
        .await
        .unwrap();
    drop(conn);

    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(token.id, "second");
    execute(&client, &claim(&token).await.unwrap().unwrap())
        .await
        .unwrap();
    message.double_ack().await.unwrap();
    fixtures::advance_peer_clock(&mut db::connection().await.unwrap(), fixture_host)
        .await
        .unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(token.id, "third");
    execute(&client, &claim(&token).await.unwrap().unwrap())
        .await
        .unwrap();
    message.double_ack().await.unwrap();
    assert_eq!(calls.as_ref().load(Ordering::SeqCst), 4);

    // A queued Accept must not outlive its exact accepted Follow relationship.
    let mut conn = db::connection().await.unwrap();
    fixtures::insert_account(
        &mut conn,
        "recipient",
        "delivery_recipient",
        "Recipient",
        Some("remote.example"),
        false,
    )
    .await
    .unwrap();
    fixtures::insert_actor(
        &mut conn,
        "recipient",
        "https://remote.example/actor",
        &format!("{origin}/inbox"),
        None,
    )
    .await
    .unwrap();
    fixtures::insert_accepted_follow(
        &mut conn,
        "recipient",
        "sender",
        Some("https://remote.example/follow"),
    )
    .await
    .unwrap();
    drop(conn);

    enqueue(
        "stale_accept",
        &format!("{origin}/inbox"),
        serde_json::json!({"type":"Accept","object":{"id":"https://remote.example/follow"}}),
    )
    .await;

    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    let job = claim(&token).await.unwrap().unwrap();
    assert!(permitted(&job).await.unwrap());

    let mut conn = db::connection().await.unwrap();
    fixtures::delete_follow(&mut conn, "recipient")
        .await
        .unwrap();
    drop(conn);
    assert!(!permitted(&job).await.unwrap());
    execute(&client, &job).await.unwrap();
    message.double_ack().await.unwrap();
    assert_eq!(calls.as_ref().load(Ordering::SeqCst), 4);

    // Four slow destinations must not block a fifth fast destination. The
    // process still admits no more than the configured five HTTP attempts.
    let delete = serde_json::json!({"type":"Delete","object":"https://local.example/note"});
    for index in 0..4 {
        enqueue(
            &format!("parallel_slow_{index}"),
            &format!("{origin}/slow/{index}"),
            delete.clone(),
        )
        .await;
    }

    let consuming_client = client.clone();
    let consuming_consumer = consumer.clone();
    let consuming =
        tokio::spawn(async move { consume(&consuming_client, consuming_consumer).await });
    assert_eq!(dispatch_ready(&js).await.unwrap(), 4);
    tokio::time::timeout(Duration::from_secs(2), async {
        while active.as_ref().load(Ordering::SeqCst) < 4 {
            started.notified().await;
        }
    })
    .await
    .unwrap();

    enqueue(
        "parallel_fast",
        &format!("{fast_origin}/fast"),
        delete.clone(),
    )
    .await;
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    tokio::time::timeout(Duration::from_secs(2), fast_done.notified())
        .await
        .unwrap();
    assert_eq!(active.as_ref().load(Ordering::SeqCst), 4);

    for index in 4..6 {
        enqueue(
            &format!("parallel_slow_{index}"),
            &format!("{origin}/slow/{index}"),
            delete.clone(),
        )
        .await;
    }
    assert_eq!(dispatch_ready(&js).await.unwrap(), 2);
    tokio::time::timeout(Duration::from_secs(2), async {
        while active.as_ref().load(Ordering::SeqCst) < 5 {
            started.notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(peak.as_ref().load(Ordering::SeqCst), 5);

    release.add_permits(6);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let mut conn = db::connection().await.unwrap();
            let delivered = federation_deliveries::table
                .filter(federation_deliveries::id.like("parallel_%"))
                .filter(federation_deliveries::delivered_at.is_not_null())
                .count()
                .get_result::<i64>(&mut conn)
                .await
                .unwrap();
            if delivered == 7 {
                break;
            }
            drop(conn);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(peak.as_ref().load(Ordering::SeqCst), 5);
    consuming.abort();

    // GC removes payload history, leaving current domain state independent.
    let mut conn = db::connection().await.unwrap();
    fixtures::fail_days_ago(&mut conn, "second", 8)
        .await
        .unwrap();
    fixtures::insert_receipt(&mut conn, "old", "sender", "hash", 31)
        .await
        .unwrap();
    drop(conn);
    cleanup().await.unwrap();

    let mut conn = db::connection().await.unwrap();
    assert_eq!(
        federation_deliveries::table
            .filter(federation_deliveries::id.eq("second"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        federation_receipts::table
            .filter(federation_receipts::activity_uri.eq("old"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        federation_deliveries::table
            .filter(federation_deliveries::id.eq_any(["first", "third"]))
            .filter(federation_deliveries::delivered_at.is_not_null())
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        2
    );
    drop(conn);

    fanout::verify_fanout_batches(&origin).await;
    fanout::verify_fanout_delivery().await;
    fanout::verify_shared_audience(&origin).await;
    js.delete_stream(STREAM).await.unwrap();
    server.abort();
    fast_server.abort();
}
