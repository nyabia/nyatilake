//! Exercises real PG leases and JetStream acknowledgements using synthetic data.
use super::*;
use clap::Parser;
use dioxus::server::axum::{extract::Path, http::StatusCode, routing::post, Json, Router};
use std::sync::{atomic::AtomicUsize, Arc};
use tokio::sync::{Notify, Semaphore};

async fn enqueue(id: &str, inbox: &str, payload: Value) {
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query("INSERT INTO federation_deliveries(id,activity_uri,actor_id,inbox_uri,activity) VALUES($1,$1,'sender',$2,$3)")
        .bind::<Text,_>(id).bind::<Text,_>(inbox).bind::<Jsonb,_>(payload).execute(&mut conn).await.unwrap();
}

async fn next(consumer: &PullConsumer) -> jetstream::Message {
    consumer
        .fetch()
        .max_messages(1)
        .expires(Duration::from_secs(2))
        .messages()
        .await
        .unwrap()
        .next()
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and NYATILAKE_TEST_NATS_URL"]
async fn dispatch_crash_retry_order_and_ack_recovery() {
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    assert!(
        Url::parse(&database)
            .unwrap()
            .path()
            .contains("federation_test"),
        "use an isolated test database"
    );
    let nats = std::env::var("NYATILAKE_TEST_NATS_URL").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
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
    let server =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });
    let config = super::super::super::config::Config::parse_from([
        "test",
        "--database-url",
        &database,
        "--nats-url",
        &nats,
        "--public-url",
        "https://local.example",
        "--federation-enabled",
        "--federation-test-origins",
        &origin,
    ]);
    config.validate().unwrap();
    assert!(super::super::super::CONFIG.set(config).is_ok());
    db::migrate(database.clone(), None).await.unwrap();
    db::init_pool(&database, 2).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query("INSERT INTO accounts(id,username,display_name,password_hash) VALUES('sender','delivery_test','Delivery test','!')")
        .execute(&mut conn).await.unwrap();
    for id in ["first", "second", "third"] {
        let payload = serde_json::json!({"id":format!("https://local.example/activities/{id}"),"type":"Delete","actor":"https://local.example/ap/actors/sender","object":"https://local.example/ap/notes/example"});
        diesel::sql_query("INSERT INTO federation_deliveries(id,activity_uri,actor_id,inbox_uri,activity) VALUES($1,$1,'sender',$2,$3)")
            .bind::<Text,_>(id).bind::<Text,_>(format!("{origin}/inbox")).bind::<Jsonb,_>(payload).execute(&mut conn).await.unwrap();
    }
    // Crash after committing a dispatch claim but before publishing its token.
    diesel::sql_query("UPDATE federation_deliveries SET dispatch_generation=1,dispatch_until=now()+interval '120 seconds' WHERE id='first'")
        .execute(&mut conn).await.unwrap();
    drop(conn);
    let (js, consumer) = queue().await.unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 0); // successors stay blocked
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query("UPDATE federation_deliveries SET dispatch_until=now()-interval '1 second' WHERE id='first'")
        .execute(&mut conn).await.unwrap();
    drop(conn);
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    let message = next(&consumer).await;
    let token: Dispatch = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(token.id, "first");
    assert_eq!(token.generation, 2);
    assert!(claim(&Dispatch {
        id: "first".into(),
        generation: 1
    })
    .await
    .unwrap()
    .is_none());
    assert!(claim(&token).await.unwrap().is_some());
    assert!(claim(&token).await.unwrap().is_none()); // live execution lease
                                                     // Recover a worker that died after claiming but before its HTTP request.
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query(
        "UPDATE federation_deliveries SET leased_until=now()-interval '1 second' WHERE id='first'",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    drop(conn);
    let client = network::client(std::slice::from_ref(&origin)).unwrap();
    let fixture_host = origin.strip_prefix("http://").unwrap();
    let mut policy_conn = db::connection().await.unwrap();
    diesel::sql_query("INSERT INTO federation_domain_rules(rule,host) VALUES('blocked',$1)")
        .bind::<Text, _>(fixture_host)
        .execute(&mut policy_conn)
        .await
        .unwrap();
    assert!(client.get(format!("{origin}/inbox")).send().await.is_err());
    diesel::sql_query("DELETE FROM federation_domain_rules WHERE rule='blocked' AND host=$1")
        .bind::<Text, _>(fixture_host)
        .execute(&mut policy_conn)
        .await
        .unwrap();
    diesel::sql_query(
        "INSERT INTO federation_suspensions(host,reason) VALUES($1,'manuallySuspended')",
    )
    .bind::<Text, _>(fixture_host)
    .execute(&mut policy_conn)
    .await
    .unwrap();
    assert!(client.get(format!("{origin}/inbox")).send().await.is_ok());
    assert!(client.post(format!("{origin}/inbox")).send().await.is_err());
    diesel::sql_query("DELETE FROM federation_suspensions WHERE host=$1")
        .bind::<Text, _>(fixture_host)
        .execute(&mut policy_conn)
        .await
        .unwrap();
    drop(policy_conn);
    let job = claim(&token).await.unwrap().unwrap();
    execute(&client, &job).await.unwrap(); // HTTP 503, durable delayed retry
    message.double_ack().await.unwrap();
    assert_eq!(dispatch_ready(&js).await.unwrap(), 0);
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query("UPDATE federation_deliveries SET next_attempt_at=now()-interval '1 second' WHERE id='first'")
        .execute(&mut conn).await.unwrap();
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
    diesel::sql_query("UPDATE federation_deliveries SET attempt_count=15 WHERE id='second'")
        .execute(&mut conn)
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
    diesel::sql_query("INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES('recipient','delivery_recipient','Recipient','!','remote.example')")
        .execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO federation_actors(account_id,actor_uri,inbox_uri,public_key_id,public_key,raw_json) VALUES('recipient','https://remote.example/actor',$1,'https://remote.example/actor#key','unused','{}')")
        .bind::<Text,_>(format!("{origin}/inbox")).execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO federation_follows(follower_id,followee_id,follow_uri,state) VALUES('recipient','sender','https://remote.example/follow','accepted')")
        .execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO follows(follower_id,followee_id) VALUES('recipient','sender')")
        .execute(&mut conn)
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
    diesel::sql_query("DELETE FROM follows WHERE follower_id='recipient'")
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::sql_query("DELETE FROM federation_follows WHERE follower_id='recipient'")
        .execute(&mut conn)
        .await
        .unwrap();
    drop(conn);
    assert!(!permitted(&job).await.unwrap());
    execute(&client, &job).await.unwrap();
    message.double_ack().await.unwrap();
    assert_eq!(calls.as_ref().load(Ordering::SeqCst), 4);

    // Three slow destinations must not block a fourth fast destination. The
    // process still admits no more than four HTTP attempts simultaneously.
    let delete = serde_json::json!({"type":"Delete","object":"https://local.example/note"});
    for index in 0..3 {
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
    assert_eq!(dispatch_ready(&js).await.unwrap(), 3);
    tokio::time::timeout(Duration::from_secs(2), async {
        while active.as_ref().load(Ordering::SeqCst) < 3 {
            started.notified().await;
        }
    })
    .await
    .unwrap();
    enqueue("parallel_fast", &format!("{origin}/fast"), delete.clone()).await;
    assert_eq!(dispatch_ready(&js).await.unwrap(), 1);
    tokio::time::timeout(Duration::from_secs(2), fast_done.notified())
        .await
        .unwrap();
    assert_eq!(active.as_ref().load(Ordering::SeqCst), 3);
    for index in 3..5 {
        enqueue(
            &format!("parallel_slow_{index}"),
            &format!("{origin}/slow/{index}"),
            delete.clone(),
        )
        .await;
    }
    assert_eq!(dispatch_ready(&js).await.unwrap(), 2);
    tokio::time::timeout(Duration::from_secs(2), async {
        while active.as_ref().load(Ordering::SeqCst) < 4 {
            started.notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(peak.as_ref().load(Ordering::SeqCst), 4);
    release.add_permits(5);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let mut conn = db::connection().await.unwrap();
            #[derive(QueryableByName)]
            struct Count { #[diesel(sql_type=BigInt)] count: i64 }
            let count = diesel::sql_query("SELECT count(*) AS count FROM federation_deliveries WHERE id LIKE 'parallel_%' AND delivered_at IS NOT NULL")
                .get_result::<Count>(&mut conn).await.unwrap().count;
            if count == 6 { break; }
            drop(conn);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(peak.as_ref().load(Ordering::SeqCst), 4);
    consuming.abort();
    // GC removes payload history, leaving current domain state independent.
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query(
        "UPDATE federation_deliveries SET failed_at=now()-interval '8 days' WHERE id='second'",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    diesel::sql_query("INSERT INTO federation_receipts(activity_uri,actor_id,digest,received_at) VALUES('old','sender','hash',now()-interval '31 days')")
        .execute(&mut conn).await.unwrap();
    drop(conn);
    cleanup().await.unwrap();
    let mut conn = db::connection().await.unwrap();
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type=BigInt)]
        count: i64,
    }
    assert_eq!(
        diesel::sql_query("SELECT count(*) AS count FROM federation_deliveries WHERE id='second'")
            .get_result::<Count>(&mut conn)
            .await
            .unwrap()
            .count,
        0
    );
    assert_eq!(
        diesel::sql_query(
            "SELECT count(*) AS count FROM federation_receipts WHERE activity_uri='old'"
        )
        .get_result::<Count>(&mut conn)
        .await
        .unwrap()
        .count,
        0
    );
    assert_eq!(
        diesel::sql_query(
            "SELECT count(*) AS count FROM federation_deliveries WHERE id IN ('first','third') AND delivered_at IS NOT NULL"
        )
        .get_result::<Count>(&mut conn)
        .await
        .unwrap()
        .count,
        2
    );
    drop(conn);
    verify_fanout_batches(&origin).await;
    verify_fanout_delivery().await;
    verify_shared_audience(&origin).await;
    js.delete_stream(STREAM).await.unwrap();
    server.abort();
}

async fn verify_fanout_batches(origin: &str) {
    use crate::server::federation::outgoing;
    use diesel_async::AsyncConnection;

    #[derive(QueryableByName)]
    struct Snapshot {
        #[diesel(sql_type=BigInt)]
        grants: i64,
        #[diesel(sql_type=BigInt)]
        shared: i64,
        #[diesel(sql_type=BigInt)]
        jobs: i64,
        #[diesel(sql_type=diesel::sql_types::Bool)]
        correct: bool,
    }

    let mut conn = db::connection().await.unwrap();
    diesel::sql_query("INSERT INTO accounts(id,username,host,display_name,password_hash,is_suspended)
        SELECT 'peer-'||i, 'peer'||i,'fanout.example','Peer','!',i=260 FROM generate_series(1,264) i")
        .execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO federation_actors(account_id,actor_uri,inbox_uri,shared_inbox_uri,public_key_id,public_key,raw_json)
        SELECT 'peer-'||i,$1||'/actors/'||i,$1||'/fanout/'||CASE WHEN i=258 THEN 1 ELSE i END,
            CASE WHEN i=1 THEN 'https://elsewhere.invalid/shared' WHEN i<>2 THEN $1||'/shared/'||((i-1)%83) END,
            'https://fanout.example/u/'||i||'#key','unused','{}' FROM generate_series(1,264) i")
        .bind::<Text,_>(origin).execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO follows(follower_id, followee_id) SELECT 'peer-'||i,'sender' FROM generate_series(1,260) i")
        .execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO blocks(blocker_id,blocked_id) VALUES('sender','peer-259')")
        .execute(&mut conn)
        .await
        .unwrap();
    for (name, visibility, expected_grants, expected_jobs, expected_shared) in [
        ("fanout-public", "public", 259, 258, 0),
        ("fanout-grouped", "public", 258, 85, 83),
        ("fanout-followers", "followers", 258, 257, 0),
        ("fanout-direct", "specified", 2, 2, 0),
    ] {
        conn.transaction::<_, diesel::result::Error, _>(async move |conn| {
            diesel::sql_query("INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id) VALUES($1,'sender','sender','fanout',$2,$1)")
                .bind::<Text,_>(name).bind::<Text,_>(visibility).execute(conn).await?;
            if name != "fanout-grouped" {
                diesel::sql_query("INSERT INTO note_mentions(note_id,account_id) VALUES($1,'peer-1'),($1,'peer-261'),($1,'peer-259')")
                    .bind::<Text,_>(name).execute(conn).await?;
            }
            if visibility=="specified" {
                diesel::sql_query("INSERT INTO misskey_note_recipients(note_id,account_id) VALUES($1,'peer-1'),($1,'peer-262')")
                    .bind::<Text,_>(name).execute(conn).await?;
            }
            outgoing::enqueue_note_created(conn,name).await.unwrap();
            outgoing::enqueue_note_created(conn,name).await.unwrap();
            Ok(())
        }).await.unwrap();
        let summary = diesel::sql_query("SELECT (SELECT count(*) FROM federation_object_recipients WHERE note_id=$1) AS grants,
            count(*) AS jobs, count(*) FILTER (WHERE public_shared) AS shared, bool_and(activity->'object'->>'type'='Note'
                AND NOT (activity->'to' ? ($4||'/actors/259') OR activity->'cc' ? ($4||'/actors/259'))
                AND (activity->'cc' ? ($4||'/actors/261'))=($1='fanout-public')
                AND (activity->'to' ? ($4||'/actors/262'))=($2='specified')) AS correct
            FROM federation_deliveries WHERE activity_uri=$3")
            .bind::<Text,_>(name).bind::<Text,_>(visibility)
            .bind::<Text,_>(super::super::identity::create_uri(name,None)).bind::<Text,_>(origin).get_result::<Snapshot>(&mut conn).await.unwrap();
        assert_eq!(
            (
                summary.grants,
                summary.jobs,
                summary.shared,
                summary.correct
            ),
            (expected_grants, expected_jobs, expected_shared, true)
        );
    }
}

async fn verify_fanout_delivery() {
    #[derive(QueryableByName)]
    struct Totals {
        #[diesel(sql_type=BigInt)]
        delivered: i64,
        #[diesel(sql_type=BigInt)]
        failed: i64,
        #[diesel(sql_type=BigInt)]
        attempts: i64,
    }
    let started = tokio::time::Instant::now();
    let (js, consumer) = queue().await.unwrap();
    let client = network::client(&super::super::super::config().federation_test_origins).unwrap();
    let relay_task = tokio::spawn(async move { relay(&js).await });
    let worker = tokio::spawn(async move { consume(&client, consumer).await });
    let sender = crate::server::schema::accounts::table
        .find("sender")
        .select(db::UserRow::as_select())
        .first::<db::UserRow>(&mut db::connection().await.unwrap())
        .await
        .unwrap();
    let mut read_times = Vec::new();
    let totals = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            use crate::models::FeedKind;
            let feed = if read_times.len().is_multiple_of(2) { FeedKind::Home } else { FeedKind::Local };
            let read = tokio::time::Instant::now();
            let page = crate::server::posts::feed_as(feed,None,None,sender.clone()).await.unwrap();
            assert!(!page.items.is_empty());
            read_times.push(read.elapsed().as_secs_f64()*1000.);
            let mut conn = db::connection().await.unwrap();
            let totals = diesel::sql_query("SELECT count(delivered_at) AS delivered, count(failed_at) AS failed,
                sum(attempt_count)::bigint AS attempts FROM federation_deliveries WHERE activity_uri LIKE '%/fanout-%'")
                .get_result::<Totals>(&mut conn).await.unwrap();
            assert_eq!(totals.failed,0);
            if totals.delivered == 602 {break totals;}
            drop(conn);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.unwrap();
    worker.abort();
    relay_task.abort();
    assert_eq!(totals.attempts, 773);
    read_times.sort_by(f64::total_cmp);
    eprintln!(
        "concurrent feed reads: {}, median {:.1} ms",
        read_times.len(),
        read_times[read_times.len() / 2]
    );
    eprintln!(
        "fanout fixture delivered {} activities to inboxes in {:.2}s ({} attempts)",
        totals.delivered,
        started.elapsed().as_secs_f64(),
        totals.attempts
    );
}

async fn verify_shared_audience(origin: &str) {
    use crate::server::federation::{identity, outgoing};
    let mut conn = db::connection().await.unwrap();
    let job = diesel::sql_query("SELECT id,actor_id,inbox_uri,activity,public_shared,attempt_count,dispatch_generation AS generation
        FROM federation_deliveries WHERE activity_uri=$1 AND inbox_uri=$2")
        .bind::<Text,_>(identity::create_uri("fanout-grouped",None))
        .bind::<Text,_>(format!("{origin}/shared/2")).get_result::<Job>(&mut conn).await.unwrap();
    assert!(job.public_shared);
    diesel::sql_query("DELETE FROM follows WHERE followee_id='sender' AND follower_id IN ('peer-3','peer-86','peer-169')")
        .execute(&mut conn).await.unwrap();
    assert!(permitted(&job).await.unwrap());
    diesel::sql_query("INSERT INTO blocks(blocker_id,blocked_id) VALUES('peer-252','sender')")
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(!permitted(&job).await.unwrap());
    outgoing::enqueue_note_deleted(&mut conn, "fanout-grouped")
        .await
        .unwrap();
    #[derive(QueryableByName)]
    struct Match {
        #[diesel(sql_type=diesel::sql_types::Bool)]
        same: bool,
    }
    let destinations = diesel::sql_query("WITH created AS (SELECT inbox_uri FROM federation_deliveries WHERE activity_uri=$1),
        deleted AS (SELECT inbox_uri FROM federation_deliveries WHERE activity->>'type'='Delete' AND activity->'object'->>'id'=$2)
        SELECT NOT EXISTS ((TABLE created EXCEPT TABLE deleted) UNION ALL (TABLE deleted EXCEPT TABLE created)) AS same")
        .bind::<Text,_>(identity::create_uri("fanout-grouped",None)).bind::<Text,_>(identity::note_uri("fanout-grouped",None))
        .get_result::<Match>(&mut conn).await.unwrap();
    assert!(destinations.same);
}
