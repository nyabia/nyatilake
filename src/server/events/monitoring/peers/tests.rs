use super::*;
use crate::server::schema::federation_site_profiles as sites;
use diesel::ExpressionMethods;
use diesel_async::AsyncConnection;
use uuid::Uuid;

async fn record(
    conn: &mut AsyncPgConnection,
    authority: &str,
    direction: &str,
    result: &str,
    status: i32,
    hours_ago: i32,
    retry_minutes: Option<i32>,
) {
    #[expect(
        clippy::disallowed_methods,
        reason = "fixture uses database-relative timestamps and bound peer fields"
    )]
    sql_query(
        r#"
        INSERT INTO federation_peer_traffic (
            authority, direction, success_count, temporary_count, rejected_count,
            last_attempt_at, last_success_at, last_result, last_status, resend_not_before
        ) VALUES (
            $1, $2, CASE WHEN $3 = 'rejected' THEN 0 ELSE 4 END, 2, 1,
            now() - $5 * interval '1 hour',
            CASE $3 WHEN 'success' THEN now() - $5 * interval '1 hour'
                    WHEN 'temporary' THEN now() - ($5 + 1) * interval '1 hour' END,
            $3, $4, now() + $6 * interval '1 minute'
        )
    "#,
    )
    .bind::<Text, _>(authority)
    .bind::<Text, _>(direction)
    .bind::<Text, _>(result)
    .bind::<Integer, _>(status)
    .bind::<Integer, _>(hours_ago)
    .bind::<Nullable<Integer>, _>(retry_minutes)
    .execute(conn)
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn peer_page_keeps_directions_together_and_excludes_expired_or_unsafe_metadata() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    let prefix = format!("peer-dashboard-{}", Uuid::new_v4().simple());
    let known: Vec<_> = (0..PAGE_SIZE)
        .map(|n| format!("{prefix}-{n:02}.example"))
        .collect();
    let invalid = format!("{prefix}-unsafe.example/private?hidden=1");
    let catalog: Vec<_> = known
        .iter()
        .chain(std::iter::once(&invalid))
        .map(|host| {
            (
                sites::host.eq(host),
                sites::name.eq(Some("Untrusted site display label")),
            )
        })
        .collect();
    diesel::insert_into(sites::table)
        .values(catalog)
        .execute(&mut conn)
        .await
        .unwrap();

    let boundary = known.last().unwrap();
    record(&mut conn, boundary, "send", "temporary", 503, 0, Some(15)).await;
    record(&mut conn, boundary, "receive", "rejected", 400, 0, None).await;
    record(
        &mut conn,
        &known[0],
        "send",
        "temporary",
        503,
        24 * 8,
        Some(-1),
    )
    .await;
    let inbound_only = format!("{prefix}-receive.example");
    record(&mut conn, &inbound_only, "receive", "success", 202, 1, None).await;
    record(
        &mut conn,
        &inbound_only,
        "send",
        "temporary",
        503,
        24 * 8,
        Some(-1),
    )
    .await;
    let expired_retry = format!("{prefix}-settled.example");
    record(
        &mut conn,
        &expired_retry,
        "send",
        "temporary",
        429,
        1,
        Some(-1),
    )
    .await;
    record(
        &mut conn,
        &format!("{prefix}-stale.example"),
        "receive",
        "success",
        202,
        24 * 8,
        None,
    )
    .await;

    let first = load_page(&mut conn, None, &prefix, None, Some("address"))
        .await
        .unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|peer| &peer.authority)
            .collect::<Vec<_>>(),
        known.iter().collect::<Vec<_>>()
    );
    let cursor: Cursor = serde_json::from_str(first.next_after.as_deref().unwrap()).unwrap();
    assert_eq!(&cursor.authority, boundary);
    assert!(first.items[0].outbound.is_none() && first.items[0].inbound.is_none());
    let peer = first.items.last().unwrap();
    let outbound = peer.outbound.as_ref().unwrap();
    assert_eq!(outbound.last_result, Outcome::Temporary);
    assert_eq!(
        (
            outbound.success_count,
            outbound.temporary_count,
            outbound.rejected_count
        ),
        (4, 2, 1)
    );
    assert!(outbound.last_success_at.unwrap() < outbound.last_attempt_at);
    assert_eq!(
        peer.inbound.as_ref().unwrap().last_result,
        Outcome::Rejected
    );
    assert_eq!(peer.inbound.as_ref().unwrap().last_status, Some(400));
    assert!(peer.inbound.as_ref().unwrap().last_success_at.is_none());
    assert!(peer.next_outbound_retry_at.unwrap() > outbound.last_attempt_at);
    let body = serde_json::to_string(&first).unwrap();
    assert!(!body.contains("Untrusted site display label") && !body.contains("/private?"));

    let second = load_page(
        &mut conn,
        first.next_after.as_deref(),
        &prefix,
        None,
        Some("address"),
    )
    .await
    .unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|peer| &peer.authority)
            .collect::<Vec<_>>(),
        [&inbound_only, &expired_retry]
    );
    assert!(second.next_after.is_none());
    assert!(second.items[0].outbound.is_none());
    assert_eq!(
        second.items[0].inbound.as_ref().unwrap().last_result,
        Outcome::Success
    );
    assert!(second.items[0].next_outbound_retry_at.is_none());
    assert!(second.items[1].outbound.is_some() && second.items[1].next_outbound_retry_at.is_none());

    let problems = load_page(&mut conn, None, &prefix, Some("problems"), None)
        .await
        .unwrap();
    assert_eq!(
        problems
            .items
            .iter()
            .map(|p| &p.authority)
            .collect::<Vec<_>>(),
        [boundary, &expired_retry]
    );
    let attempts = load_page(&mut conn, None, &prefix, None, Some("recent"))
        .await
        .unwrap();
    assert_eq!(attempts.items[0].authority, *boundary);
    assert_eq!(attempts.items[1].authority, inbound_only);
    assert_eq!(attempts.items[2].authority, expired_retry);
    let unobserved = load_page(&mut conn, None, &prefix, Some("unobserved"), None)
        .await
        .unwrap();
    assert_eq!(unobserved.items.len(), PAGE_SIZE - 1);
    assert!(unobserved
        .items
        .iter()
        .all(|p| p.inbound.is_none() && p.outbound.is_none()));
    let successful = load_page(&mut conn, None, &prefix, Some("successful"), None)
        .await
        .unwrap();
    assert_eq!(successful.items[0].authority, inbound_only);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn peer_ranked_cursor_keeps_tied_failures_before_a_newer_success() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    let prefix = format!("ranked-dashboard-{}", Uuid::new_v4().simple());
    let first_problem = format!("{prefix}-a00.example");
    let last_problem = format!("{prefix}-a{PAGE_SIZE:02}.example");
    let successful = format!("{prefix}-b.example");
    for n in 0..=PAGE_SIZE {
        let host = format!("{prefix}-a{n:02}.example");
        record(&mut conn, &host, "send", "temporary", 503, 2, None).await;
    }
    record(&mut conn, &successful, "receive", "success", 202, 0, None).await;

    let first = load_page(&mut conn, None, &prefix, None, None)
        .await
        .unwrap();
    assert_eq!(first.items[0].authority, first_problem);
    assert_eq!(first.items.len(), PAGE_SIZE);
    let second = load_page(&mut conn, first.next_after.as_deref(), &prefix, None, None)
        .await
        .unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|p| &p.authority)
            .collect::<Vec<_>>(),
        [&last_problem, &successful]
    );
    assert!(second.next_after.is_none());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn stopped_peers_remain_discoverable_once_after_profile_and_traffic_expire() {
    use crate::server::federation::retirement::federation_retired_peers as stopped;
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    let prefix = format!("closed-dashboard-{}", Uuid::new_v4().simple());
    let observed = format!("{prefix}-a.example");
    let known = format!("{prefix}-b.example");
    let expired = format!("{prefix}-c.example");
    let active = format!("{prefix}-d.example");
    let peers = [&observed, &known, &expired];

    for authority in peers {
        diesel::insert_into(stopped::table)
            .values(stopped::authority.eq(authority))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    for host in [&observed, &known, &active] {
        diesel::insert_into(sites::table)
            .values(sites::host.eq(host))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    record(&mut conn, &observed, "receive", "success", 202, 0, None).await;
    record(&mut conn, &expired, "send", "temporary", 503, 24 * 8, None).await;

    let closed = load_page(&mut conn, None, &prefix, Some("closed"), Some("address"))
        .await
        .unwrap();
    assert!(closed.items.iter().all(|p| p.closed));
    assert_eq!(
        closed
            .items
            .iter()
            .map(|p| &p.authority)
            .collect::<Vec<_>>(),
        peers
    );
    let all = load_page(&mut conn, None, &prefix, None, Some("address"))
        .await
        .unwrap();
    assert_eq!(
        all.items
            .iter()
            .map(|p| (&p.authority, p.closed))
            .collect::<Vec<_>>(),
        [
            (&observed, true),
            (&known, true),
            (&expired, true),
            (&active, false)
        ]
    );
}
