use super::*;
use crate::server::{federation::policy, schema::federation_suspensions as suspensions};
use uuid::Uuid;

#[test]
fn retirement_requires_an_unambiguous_remote_authority() {
    let normalize = |s| target(s, "https://local.example");
    for input in [
        "",
        "local.example.",
        "LOCAL.example:443",
        "local.example:8443",
        "a@peer.example",
        "peer.example/path",
        "https://peer.example",
        "peer.example?x",
        "*.example",
        "peer..example",
        "peer.example:",
        "peer.example:0",
        "peer.example:70000",
        "peer.example#host",
        "127.1",
    ] {
        assert!(normalize(input).is_err(), "{input}");
    }
    assert_eq!(normalize(" Peer.EXAMPLE.:443 ").unwrap(), "peer.example");
    assert_eq!(normalize("peer.example:8443").unwrap(), "peer.example:8443");
    assert_eq!(normalize("[::1]:8123").unwrap(), "[::1]:8123");
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn closed_peer_rejects_late_import_and_purge_needs_confirmation_and_current_counts() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let host = format!("retire-{}.example", Uuid::new_v4().simple());
    let inbox = Url::parse(&format!("https://{host}./inbox")).unwrap();
    let child = Url::parse(&format!("https://sub.{host}/")).unwrap();
    let port = Url::parse(&format!("https://{host}:8123/")).unwrap();
    assert!(policy::allowed(&mut conn, &inbox, true).await.unwrap());

    let state = apply(&mut conn, host.clone(), PeerAction::Stop)
        .await
        .unwrap();
    assert!(state.closed);
    for delivery in [false, true] {
        assert!(!policy::allowed(&mut conn, &inbox, delivery).await.unwrap());
        assert!(policy::allowed(&mut conn, &child, delivery).await.unwrap());
        assert!(policy::allowed(&mut conn, &port, delivery).await.unwrap());
    }
    assert!(!lock_open(&mut conn, &host).await.unwrap());

    let purge = |confirmation: &str, expected| PeerAction::Purge {
        confirmation: confirmation.to_owned(),
        expected,
    };
    let mut stale = state.counts;
    stale.notes += 1;
    for (action, status) in [
        (purge("another.example", state.counts), 400),
        (purge(&host, stale), 409),
    ] {
        let result = apply(&mut conn, host.clone(), action).await;
        assert!(matches!(result, Err(ServerFnError::ServerError { code, .. }) if code == status));
    }
    let cleaned = apply(&mut conn, host.clone(), purge(&host, state.counts))
        .await
        .unwrap();
    assert!(cleaned.closed);
    assert!(!policy::allowed(&mut conn, &inbox, false).await.unwrap());

    diesel::insert_into(suspensions::table)
        .values((
            suspensions::host.eq(&host),
            suspensions::reason.eq("manuallySuspended"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let resumed = apply(&mut conn, host.clone(), PeerAction::Resume)
        .await
        .unwrap();
    assert!(!resumed.closed);
    assert!(policy::allowed(&mut conn, &inbox, false).await.unwrap());
    assert!(!policy::allowed(&mut conn, &inbox, true).await.unwrap());
    assert!(matches!(
        apply(&mut conn, host.clone(), purge(&host, resumed.counts)).await,
        Err(ServerFnError::ServerError { code: 409, .. })
    ));
    diesel::delete(suspensions::table.find(host))
        .execute(&mut conn)
        .await
        .unwrap();
}
