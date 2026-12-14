//! Fanout audience/destination assertions for `outgoing::enqueue_note_created`.
//!
//! Rows are inserted with typed batch inserts and read with typed selects, then
//! compared in Rust so the expectations are ordinary values.
use super::fixtures;
use super::*;
use crate::server::accounts::UserRow;
use diesel::prelude::QueryDsl;

pub(super) async fn verify_fanout_batches(origin: &str) {
    use crate::server::federation::outgoing;

    let mut conn = db::connection().await.unwrap();
    let peers = (1..=264_i32)
        .map(|index| {
            (
                format!("peer-{index}"),
                format!("peer{index}"),
                index == 260,
            )
        })
        .collect::<Vec<_>>();
    diesel::insert_into(crate::server::schema::accounts::table)
        .values(
            peers
                .iter()
                .map(|(id, username, suspended)| {
                    (
                        crate::server::schema::accounts::id.eq(id.clone()),
                        crate::server::schema::accounts::username.eq(username.clone()),
                        crate::server::schema::accounts::host.eq(Some("fanout.example")),
                        crate::server::schema::accounts::display_name.eq("Peer"),
                        crate::server::schema::accounts::password_hash.eq("!"),
                        crate::server::schema::accounts::is_suspended.eq(*suspended),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(crate::server::schema::federation_actors::table)
        .values(
            (1..=264_i32)
                .map(|index| {
                    let inbox_peer = if index == 258 { 1 } else { index };
                    let shared = match index {
                        1 => Some("https://elsewhere.invalid/shared".to_string()),
                        2 => None,
                        _ => Some(format!("{origin}/shared/{}", (index - 1) % 83)),
                    };
                    (
                        crate::server::schema::federation_actors::account_id
                            .eq(format!("peer-{index}")),
                        crate::server::schema::federation_actors::actor_uri
                            .eq(format!("{origin}/actors/{index}")),
                        crate::server::schema::federation_actors::inbox_uri
                            .eq(format!("{origin}/fanout/{inbox_peer}")),
                        crate::server::schema::federation_actors::shared_inbox_uri.eq(shared),
                        crate::server::schema::federation_actors::public_key_id
                            .eq(format!("https://fanout.example/u/{index}#key")),
                        crate::server::schema::federation_actors::public_key.eq("unused"),
                        crate::server::schema::federation_actors::raw_json
                            .eq(serde_json::json!({})),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(crate::server::schema::follows::table)
        .values(
            (1..=260_i32)
                .map(|index| {
                    (
                        crate::server::schema::follows::follower_id.eq(format!("peer-{index}")),
                        crate::server::schema::follows::followee_id.eq("sender"),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    fixtures::insert_block(&mut conn, "sender", "peer-259")
        .await
        .unwrap();

    for (name, visibility, expected_grants, expected_jobs, expected_shared) in [
        ("fanout-public", "public", 259, 258, 0),
        ("fanout-grouped", "public", 258, 85, 83),
        ("fanout-followers", "followers", 258, 257, 0),
        ("fanout-direct", "specified", 2, 2, 0),
    ] {
        use diesel_async::AsyncConnection;
        conn.transaction::<_, diesel::result::Error, _>(async |conn| {
            fixtures::insert_note(conn, name, visibility).await?;
            if name != "fanout-grouped" {
                fixtures::insert_mentions(conn, name, &["peer-1", "peer-261", "peer-259"]).await?;
            }
            if visibility == "specified" {
                fixtures::insert_misskey_recipients(conn, name, &["peer-1", "peer-262"]).await?;
            }
            outgoing::enqueue_note_created(conn, name).await.unwrap();
            outgoing::enqueue_note_created(conn, name).await.unwrap();
            Ok(())
        })
        .await
        .unwrap();

        let activity_uri = super::super::super::identity::create_uri(name, None);
        let grants = crate::server::schema::federation_object_recipients::table
            .filter(crate::server::schema::federation_object_recipients::note_id.eq(name))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap();
        let deliveries = fixtures::deliveries_for_note(&mut conn, &activity_uri)
            .await
            .unwrap();
        let shared = deliveries.iter().filter(|(_, _, public)| *public).count();
        let blocked_actor = format!("{origin}/actors/259");
        let mentioned_actor = format!("{origin}/actors/261");
        let direct_actor = format!("{origin}/actors/262");
        let addresses = |activity: &Value, field: &str, actor: &str| {
            activity["object"][field]
                .as_array()
                .is_some_and(|values| values.iter().any(|value| value.as_str() == Some(actor)))
        };
        for (_, activity, _) in &deliveries {
            assert_eq!(activity["object"]["type"], "Note");
            assert!(
                !addresses(activity, "to", &blocked_actor)
                    && !addresses(activity, "cc", &blocked_actor)
            );
            assert_eq!(
                addresses(activity, "cc", &mentioned_actor),
                name == "fanout-public"
            );
            assert_eq!(
                addresses(activity, "to", &direct_actor),
                visibility == "specified"
            );
        }
        assert_eq!(
            (grants, deliveries.len(), shared),
            (expected_grants, expected_jobs, expected_shared),
            "{name}"
        );
    }
}

pub(super) async fn verify_fanout_delivery() {
    let started = tokio::time::Instant::now();
    let (js, consumer) = queue().await.unwrap();
    let client =
        network::client(&super::super::super::super::config().federation_test_origins).unwrap();
    let wake = js.clone();
    let fixture = Url::parse(&crate::server::config().federation_test_origins[0]).unwrap();
    let relay_task = tokio::spawn(async move { relay(&js).await });
    let worker = tokio::spawn(async move { consume(&client, consumer).await });

    let sender = crate::server::schema::accounts::table
        .find("sender")
        .select(UserRow::as_select())
        .first::<UserRow>(&mut db::connection().await.unwrap())
        .await
        .unwrap();

    let mut read_times = Vec::new();
    let totals = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            use crate::models::feed::FeedKind;
            let feed = if read_times.len().is_multiple_of(2) {
                FeedKind::Home
            } else {
                FeedKind::Local
            };
            let read = tokio::time::Instant::now();
            let page = crate::server::feeds::feed_as(feed, None, None, sender.clone())
                .await
                .unwrap();
            assert!(!page.items.is_empty());
            read_times.push(read.elapsed().as_secs_f64() * 1000.);

            let mut conn = db::connection().await.unwrap();
            // All 264 synthetic destinations share one HTTP listener. Advance this
            // fixture's host clock; each actual failed job still waits its own retry.
            let advanced = fixtures::advance_peer_clock(&mut conn, fixture.authority())
                .await
                .unwrap();
            let totals = fixtures::fanout_totals(&mut conn).await.unwrap();
            assert_eq!(totals.1, 0);
            if totals.0 == 602 {
                break totals;
            }
            drop(conn);
            if advanced > 0 {
                dispatch_ready(&wake).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    worker.abort();
    relay_task.abort();
    assert_eq!(totals.2, 773);

    read_times.sort_by(f64::total_cmp);
    eprintln!(
        "concurrent feed reads: {}, median {:.1} ms",
        read_times.len(),
        read_times[read_times.len() / 2]
    );
    eprintln!(
        "fanout fixture delivered {} activities to inboxes in {:.2}s ({} attempts)",
        totals.0,
        started.elapsed().as_secs_f64(),
        totals.2
    );
}

pub(super) async fn verify_shared_audience(origin: &str) {
    use crate::server::federation::{identity, outgoing};

    let mut conn = db::connection().await.unwrap();
    let create_uri = identity::create_uri("fanout-grouped", None);
    let shared_inbox = format!("{origin}/shared/2");
    let job = crate::server::schema::federation_deliveries::table
        .filter(crate::server::schema::federation_deliveries::activity_uri.eq(&create_uri))
        .filter(crate::server::schema::federation_deliveries::inbox_uri.eq(&shared_inbox))
        .select((
            crate::server::schema::federation_deliveries::public_shared,
            crate::server::schema::federation_deliveries::activity,
        ))
        .first::<(bool, Value)>(&mut conn)
        .await
        .unwrap();
    assert!(job.0);

    fixtures::delete_followers(&mut conn, "sender", &["peer-3", "peer-86", "peer-169"])
        .await
        .unwrap();
    // The permission check takes the stored `Job` row, so build one from the
    // same typed columns the worker reads.
    let job = delivery_job(&mut conn, &create_uri, &shared_inbox).await;
    assert!(permitted(&job).await.unwrap());
    fixtures::insert_block(&mut conn, "peer-252", "sender")
        .await
        .unwrap();
    assert!(!permitted(&job).await.unwrap());

    // Peer 258 has the same personal inbox but is queued at its shared inbox.
    // Blocking peer 1 must cancel the history-backed personal delivery anyway.
    let personal = delivery_job(&mut conn, &create_uri, &format!("{origin}/fanout/1")).await;
    assert!(!personal.public_shared);
    assert!(permitted(&personal).await.unwrap());
    fixtures::insert_block(&mut conn, "sender", "peer-1")
        .await
        .unwrap();
    assert!(!permitted(&personal).await.unwrap());

    // Restricted deliveries remain contingent on the original recipient's
    // current relationship and current personal inbox, independently of media.
    use crate::server::schema::{federation_actors, misskey_note_recipients};
    let direct = delivery_job(
        &mut conn,
        &identity::create_uri("fanout-direct", None),
        &format!("{origin}/fanout/262"),
    )
    .await;
    assert!(permitted(&direct).await.unwrap());
    diesel::delete(
        misskey_note_recipients::table
            .filter(misskey_note_recipients::note_id.eq("fanout-direct"))
            .filter(misskey_note_recipients::account_id.eq("peer-262")),
    )
    .execute(&mut conn)
    .await
    .unwrap();
    assert!(!permitted(&direct).await.unwrap());
    fixtures::insert_misskey_recipients(&mut conn, "fanout-direct", &["peer-262"])
        .await
        .unwrap();
    diesel::update(federation_actors::table.find("peer-262"))
        .set(federation_actors::inbox_uri.eq(format!("{origin}/moved/262")))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(!permitted(&direct).await.unwrap());
    diesel::update(federation_actors::table.find("peer-262"))
        .set(federation_actors::inbox_uri.eq(format!("{origin}/fanout/262")))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(permitted(&direct).await.unwrap());

    let followers = delivery_job(
        &mut conn,
        &identity::create_uri("fanout-followers", None),
        &format!("{origin}/fanout/4"),
    )
    .await;
    assert!(permitted(&followers).await.unwrap());
    fixtures::delete_followers(&mut conn, "sender", &["peer-4"])
        .await
        .unwrap();
    assert!(!permitted(&followers).await.unwrap());

    outgoing::enqueue_note_deleted(&mut conn, "fanout-grouped")
        .await
        .unwrap();
    let created = fixtures::deliveries_for_note(&mut conn, &create_uri)
        .await
        .unwrap()
        .into_iter()
        .map(|(inbox, _, _)| inbox)
        .collect::<std::collections::BTreeSet<_>>();
    // A Delete row carries its own activity URI, so its inboxes cannot be found
    // by the note URI; read the typed rows and match the payload in Rust.
    let note_uri = identity::note_uri("fanout-grouped", None);
    let deleted = crate::server::schema::federation_deliveries::table
        .select((
            crate::server::schema::federation_deliveries::inbox_uri,
            crate::server::schema::federation_deliveries::activity,
        ))
        .load::<(String, Value)>(&mut conn)
        .await
        .unwrap()
        .into_iter()
        .filter(|(_, activity)| {
            activity["type"] == "Delete" && activity["object"]["id"] == note_uri
        })
        .map(|(inbox, _)| inbox)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(created, deleted);
}

async fn delivery_job(
    conn: &mut diesel_async::AsyncPgConnection,
    activity_uri: &str,
    inbox_uri: &str,
) -> super::Job {
    use crate::server::schema::federation_deliveries as d;
    d::table
        .filter(d::activity_uri.eq(activity_uri))
        .filter(d::inbox_uri.eq(inbox_uri))
        .select(super::Job::as_select())
        .first(conn)
        .await
        .unwrap()
}
