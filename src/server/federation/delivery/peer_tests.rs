use super::*;
use crate::server::federation::{inbox, instance::KeyPair, peer::federation_peer_traffic as p};
use chrono::{DateTime, Utc};
use clap::Parser;
use dioxus::server::axum::{
    body::Body,
    http::{header, Request, StatusCode},
    routing::{get, post},
    Router,
};
use serde_json::json;
use std::sync::{atomic::AtomicUsize, Arc};

#[test]
fn retry_after_uses_bounded_seconds_and_http_dates() {
    let received_at = "2026-12-04T12:00:00Z".parse().unwrap();
    let seconds = |s: &str| retry_after(Some(&s.parse().unwrap()), received_at);
    assert_eq!(seconds("Fri, 04 Dec 2026 12:02:30 GMT"), 150);
    assert_eq!(seconds("Fri, 04 Dec 2026 10:00:00 GMT"), 0);
    assert_eq!(seconds("3601"), 3600);
    assert_eq!(seconds("99999999999999999999999999"), 3600);
    assert_eq!(seconds("not a delay"), 0);
}

struct Fixture {
    origin: Url,
    private_key: String,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn start(throttle: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin: Url = format!("http://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let actor = origin.join("actor").unwrap();
        let keys = KeyPair::generate().await.unwrap();
        let profile = json!({"@context": "https://www.w3.org/ns/activitystreams", "type": "Person",
            "id": actor, "preferredUsername": "reader", "inbox": origin.join("inbox").unwrap(),
            "publicKey": {"id": format!("{actor}#key"), "owner": actor, "publicKeyPem": keys.public_key}}).to_string();
        let calls = Arc::new(AtomicUsize::new(0));
        let other = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route(
                "/actor",
                get(move || {
                    let body = profile.clone();
                    async move { ([(header::CONTENT_TYPE, "application/activity+json")], body) }
                }),
            )
            .route(
                "/inbox",
                post(move || {
                    let sequence = calls.fetch_add(1, Ordering::SeqCst);
                    async move {
                        if throttle && sequence == 0 {
                            (
                                StatusCode::TOO_MANY_REQUESTS,
                                [(header::RETRY_AFTER, "600")],
                            )
                        } else {
                            (StatusCode::ACCEPTED, [(header::RETRY_AFTER, "0")])
                        }
                    }
                }),
            )
            .route(
                "/other",
                post(move || {
                    let first = other.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        if first {
                            StatusCode::SERVICE_UNAVAILABLE
                        } else {
                            StatusCode::ACCEPTED
                        }
                    }
                }),
            )
            .route("/reject", post(|| async { StatusCode::GONE }));
        let server =
            tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });
        Self {
            origin,
            private_key: keys.private_key,
            server,
        }
    }

    async fn inbound(&self, kind: &str, signed: bool) -> StatusCode {
        let actor = self.origin.join("actor").unwrap();
        let body = serde_json::to_vec(&json!({"@context": "https://www.w3.org/ns/activitystreams",
            "id": self.origin.join(&format!("activities/{kind}")).unwrap(), "type": kind, "actor": actor,
            "object": {"type": "Person", "id": actor}})).unwrap();
        let uri: Uri = "https://local.example/ap/inbox".parse().unwrap();
        let mut request = Request::post(uri.clone())
            .header(header::HOST, "local.example")
            .header(header::CONTENT_TYPE, "application/activity+json")
            .body(Body::empty())
            .unwrap();
        if signed {
            signature::sign(
                &Method::POST,
                &uri,
                request.headers_mut(),
                &body,
                &format!("{actor}#key"),
                &self.private_key,
            )
            .unwrap();
        }
        *request.body_mut() = Body::from(body);
        inbox::receive(request).await.status()
    }
}

async fn verified_burst(
    slow: &Fixture,
    good: &Fixture,
    conn: &mut diesel_async::AsyncPgConnection,
) {
    let gate = tokio::sync::Notify::new();
    let actor_uri = slow.origin.join("actor").unwrap();
    let peer = peer::Authority::from_url(&actor_uri).unwrap();
    let acquire = async {
        gate.notified().await;
        futures_util::future::join_all((0..4).map(|_| slow.inbound("Update", true))).await
    };
    // Hold exactly this actor's existing transaction lock. Its four verified
    // requests cannot finish while we exercise another sender through the same inbox.
    let hold = conn.transaction::<_, anyhow::Error, _>(async |conn| {
        actor::lock_person(conn, actor_uri.as_str()).await?;
        gate.notify_one();
        tokio::time::timeout(Duration::from_secs(15), async {
            while !peer::slots_full(&peer) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        assert_eq!(
            slow.inbound("Update", true).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(good.inbound("Update", false).await, StatusCode::BAD_REQUEST);
        assert_eq!(good.inbound("Update", true).await, StatusCode::ACCEPTED);
        Ok(())
    });
    let (statuses, result) = tokio::join!(acquire, hold);
    result.unwrap();
    assert_eq!(statuses, [StatusCode::ACCEPTED; 4]);
}

async fn execute_next(
    client: &reqwest_middleware::ClientWithMiddleware,
    consumer: &PullConsumer,
) -> String {
    let message = next(consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    process_message(client, message).await.unwrap();
    token.id
}

#[tokio::test]
#[ignore = "requires fresh isolated NYATILAKE_TEST_DATABASE_URL and NYATILAKE_TEST_NATS_URL"]
async fn two_peer_recovery_preserves_directions_and_budget() {
    let (database, nats) = isolated_endpoints();
    let (slow, good) = tokio::join!(Fixture::start(true), Fixture::start(false));
    let origins = format!(
        "{},{}",
        slow.origin.origin().ascii_serialization(),
        good.origin.origin().ascii_serialization()
    );
    let config = crate::server::config::Config::parse_from([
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
    config.validate().unwrap();
    let client = network::client(&config.federation_test_origins).unwrap();
    assert!(crate::server::CONFIG.set(config).is_ok());
    db::migrate(database.clone(), None).await.unwrap();
    db::init_pool(&database, 12).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    fixtures::insert_account(&mut conn, "sender", "sender", "Sender", None, false)
        .await
        .unwrap();
    let delete = json!({"type":"Delete", "object":"https://local.example/ap/notes/test"});
    fixtures::insert_delivery(
        &mut conn,
        "slow",
        slow.origin.join("inbox").unwrap().as_str(),
        delete.clone(),
    )
    .await
    .unwrap();
    fixtures::insert_delivery(
        &mut conn,
        "buffered",
        slow.origin.join("other").unwrap().as_str(),
        delete.clone(),
    )
    .await
    .unwrap();
    fixtures::claim_dispatch_and_die(&mut conn, "buffered", 1)
        .await
        .unwrap();
    let (js, consumer) = queue().await.unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    assert_eq!(execute_next(&client, &consumer).await, "slow");
    assert!(claim(&fixtures::token("buffered", 1))
        .await
        .unwrap()
        .is_none());
    let budget = federation_deliveries::table
        .find("buffered")
        .select((
            federation_deliveries::attempt_count,
            federation_deliveries::dispatch_until,
        ))
        .first::<(i32, Option<DateTime<Utc>>)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(budget, (0, None));

    let slow_send = || p::table.find((slow.origin.authority(), "send"));
    let (attempt, until) = slow_send()
        .select((p::last_attempt_at, p::resend_not_before.assume_not_null()))
        .first::<(DateTime<Utc>, DateTime<Utc>)>(&mut conn)
        .await
        .unwrap();
    assert!((600..=3600).contains(&(until - attempt).num_seconds()));
    verified_burst(&slow, &good, &mut conn).await;
    assert_eq!(slow.inbound("View", true).await, StatusCode::BAD_REQUEST);
    enqueue(
        "healthy",
        good.origin.join("inbox").unwrap().as_str(),
        delete.clone(),
    )
    .await;
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    assert_eq!(execute_next(&client, &consumer).await, "healthy");
    enqueue("gone", good.origin.join("reject").unwrap().as_str(), delete).await;
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    assert_eq!(execute_next(&client, &consumer).await, "gone");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = p::table
                .find((slow.origin.authority(), "receive"))
                .select((
                    p::success_count,
                    p::temporary_count,
                    p::rejected_count,
                    p::last_result,
                    p::last_status,
                    p::resend_not_before,
                ))
                .first::<(i64, i64, i64, String, Option<i32>, Option<DateTime<Utc>>)>(&mut conn)
                .await
                .optional()
                .unwrap();
            if row == Some((4, 1, 1, "rejected".into(), Some(400), None)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        p::table
            .find((good.origin.authority(), "receive"))
            .select((p::success_count, p::temporary_count, p::rejected_count))
            .first::<(i64, i64, i64)>(&mut conn)
            .await
            .unwrap(),
        (1, 0, 0)
    );
    assert_eq!(
        slow_send()
            .select((p::last_status, p::temporary_count, p::resend_not_before))
            .first::<(Option<i32>, i64, Option<DateTime<Utc>>)>(&mut conn)
            .await
            .unwrap(),
        (Some(429), 1, Some(until))
    );
    assert_eq!(
        p::table
            .find((good.origin.authority(), "send"))
            .select((
                p::success_count,
                p::rejected_count,
                p::last_status,
                p::resend_not_before
            ))
            .first::<(i64, i64, Option<i32>, Option<DateTime<Utc>>)>(&mut conn)
            .await
            .unwrap(),
        (1, 1, Some(410), None)
    );

    fixtures::advance_peer_clock(&mut conn, slow.origin.authority())
        .await
        .unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    assert_eq!(execute_next(&client, &consumer).await, "buffered");
    let (attempt, until, streak) = slow_send()
        .select((
            p::last_attempt_at,
            p::resend_not_before.assume_not_null(),
            p::failure_streak,
        ))
        .first::<(DateTime<Utc>, DateTime<Utc>, i32)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(streak, 2);
    assert!((4..=5).contains(&(until - attempt).num_seconds()));
    fixtures::advance_peer_clock(&mut conn, slow.origin.authority())
        .await
        .unwrap();
    fixtures::set_next_attempt_now(&mut conn, "buffered")
        .await
        .unwrap();
    fixtures::set_next_attempt_now(&mut conn, "slow")
        .await
        .unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 2);
    let mut recovered = vec![
        execute_next(&client, &consumer).await,
        execute_next(&client, &consumer).await,
    ];
    recovered.sort();
    assert_eq!(recovered, ["buffered", "slow"]);
    assert_eq!(
        slow_send()
            .select((p::success_count, p::failure_streak, p::resend_not_before))
            .first::<(i64, i32, Option<DateTime<Utc>>)>(&mut conn)
            .await
            .unwrap(),
        (2, 0, None)
    );
    diesel::update(p::table.find((good.origin.authority(), "receive")))
        .set(p::last_attempt_at.eq(now.into_sql::<Timestamptz>() - 8.days()))
        .execute(&mut conn)
        .await
        .unwrap();
    cleanup().await.unwrap();
    assert_eq!(
        p::table
            .find((good.origin.authority(), "receive"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        p::table
            .find((good.origin.authority(), "send"))
            .select(p::rejected_count)
            .first::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
    js.delete_stream(STREAM).await.unwrap();
    slow.server.abort();
    good.server.abort();
}
