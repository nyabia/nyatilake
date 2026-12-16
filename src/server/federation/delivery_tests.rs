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

#[test]
fn jetstream_federation_stream_admits_larger_storage_and_message_count() {
    use jetstream::stream::{Config, DiscardPolicy, RetentionPolicy, StorageType};

    let mut cfg = Config {
        subjects: vec![SUBJECT.into()],
        retention: RetentionPolicy::WorkQueue,
        discard: DiscardPolicy::New,
        storage: StorageType::File,
        max_messages: 100_000,
        max_bytes: 64 * 1024 * 1024,
        max_message_size: 1024,
        ..Default::default()
    };
    validate_delivery_stream(&cfg).unwrap();

    for unbounded in [0, -1] {
        assert!(validate_delivery_stream(&Config {
            max_messages: unbounded,
            ..cfg.clone()
        })
        .is_err());
        assert!(validate_delivery_stream(&Config {
            max_bytes: unbounded,
            ..cfg.clone()
        })
        .is_err());
    }
    for max_message_size in [0, -1, 1025] {
        assert!(validate_delivery_stream(&Config {
            max_message_size,
            ..cfg.clone()
        })
        .is_err());
    }
    cfg.discard = DiscardPolicy::Old;
    assert!(validate_delivery_stream(&cfg).is_err());
}

#[test]
fn jetstream_deliveries_consumer_admits_larger_ack_capacity() {
    use jetstream::consumer::{AckPolicy, Config};

    let mut cfg = Config {
        ack_policy: AckPolicy::Explicit,
        filter_subject: SUBJECT.into(),
        ack_wait: Duration::from_secs(90),
        max_deliver: -1,
        max_ack_pending: 256,
        ..Default::default()
    };
    validate_delivery_consumer(&cfg).unwrap();

    for max_ack_pending in [0, -1] {
        assert!(validate_delivery_consumer(&Config {
            max_ack_pending,
            ..cfg.clone()
        })
        .is_err());
    }
    cfg.max_deliver = 1;
    assert!(validate_delivery_consumer(&cfg).is_err());
}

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
