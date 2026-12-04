//! Exercises real PG leases and JetStream acknowledgements using synthetic data.
use super::*;

// A `#[path]`-declared module resolves its children next to itself, so the
// responsibility submodules name their directory explicitly.
#[path = "delivery_tests/fanout.rs"]
mod fanout;
#[path = "delivery_tests/fixtures.rs"]
mod fixtures;
#[path = "delivery_tests/lease.rs"]
mod lease;
#[path = "delivery/peer_tests.rs"]
mod peer_traffic;

/// Inserts one delivery intent for the synthetic `sender` account.
async fn enqueue(id: &str, inbox: &str, payload: Value) {
    let mut conn = db::connection().await.unwrap();
    fixtures::insert_delivery(&mut conn, id, inbox, payload)
        .await
        .unwrap();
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

/// Reads the isolated PG/NATS endpoints from the environment and refuses to run
/// against a database that is not dedicated to federation tests.
fn isolated_endpoints() -> (String, String) {
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    assert!(
        Url::parse(&database)
            .unwrap()
            .path()
            .contains("federation_test"),
        "use an isolated test database"
    );
    let nats = std::env::var("NYATILAKE_TEST_NATS_URL").unwrap();
    (database, nats)
}
