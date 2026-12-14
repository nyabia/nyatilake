use super::run_once;
use crate::server::{
    db,
    federation::{
        actor::FederatedActor,
        identity, instance, network,
        reference::{self, Fetched, ReferenceKind},
    },
    schema::{
        accounts, federation_actors, federation_parent_lookups, federation_pending_replies, notes,
    },
};
use clap::Parser;
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    routing::get,
    Router,
};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use url::Url;

const CHILD_AUTHOR: &str = "parent_lookup_child_author";

struct Peer {
    origin: String,
    public_key: String,
    mode: Mode,
    requests: AtomicUsize,
}

#[derive(Clone, Copy)]
enum Mode {
    Public,
    Private,
    SuspendWhileFetching,
    Cycle,
}

impl Peer {
    fn uri(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }
}

async fn document(
    State(peer): State<Arc<Peer>>,
    Path(path): Path<String>,
) -> (StatusCode, [(header::HeaderName, &'static str); 1], String) {
    peer.requests.fetch_add(1, Ordering::SeqCst);
    let object = match path.as_str() {
        "parent" => json!({
            "@context":"https://www.w3.org/ns/activitystreams",
            "id":peer.uri("/objects/parent"), "type":"Note",
            "attributedTo":peer.uri("/actors/parent"), "content":"parent",
            "to": if matches!(peer.mode, Mode::Private) {
                json!([peer.uri("/actors/parent/followers")])
            } else {
                json!(["https://www.w3.org/ns/activitystreams#Public"])
            },
            "inReplyTo":peer.uri(if matches!(peer.mode, Mode::Cycle) {
                "/objects/child"
            } else {
                "/objects/grandparent"
            })
        }),
        _ => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/activity+json")],
                String::new(),
            )
        }
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/activity+json")],
        object.to_string(),
    )
}

async fn person(
    State(peer): State<Arc<Peer>>,
) -> ([(header::HeaderName, &'static str); 1], String) {
    peer.requests.fetch_add(1, Ordering::SeqCst);
    if matches!(peer.mode, Mode::SuspendWhileFetching) {
        let mut conn = db::connection().await.unwrap();
        diesel::update(accounts::table.find(CHILD_AUTHOR))
            .set(accounts::is_suspended.eq(true))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let actor = peer.uri("/actors/parent");
    let object = json!({
        "@context":"https://www.w3.org/ns/activitystreams", "id":actor,
        "type":"Person", "preferredUsername":"parent", "inbox":peer.uri("/inbox"),
        "publicKey":{"id":format!("{actor}#main-key"),"owner":actor,"publicKeyPem":peer.public_key}
    });
    (
        [(header::CONTENT_TYPE, "application/activity+json")],
        object.to_string(),
    )
}

struct Fixture {
    peer: Arc<Peer>,
    client: reqwest_middleware::ClientWithMiddleware,
    child_id: String,
    task: tokio::task::JoinHandle<()>,
}

async fn fixture(mode: Mode) -> Fixture {
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL")
        .expect("dedicated loopback PostgreSQL database required");
    assert!(
        Url::parse(&database).is_ok_and(|url| {
            matches!(url.scheme(), "postgres" | "postgresql")
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && url.path().contains("_test")
        }),
        "use a fresh isolated loopback test database"
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let config = crate::server::config::Config::parse_from([
        "test",
        "--database-url",
        &database,
        "--public-url",
        "https://parent-lookup-local.example",
        "--federation-enabled",
        "--federation-test-origins",
        &origin,
    ]);
    config.validate().unwrap();
    assert!(
        crate::server::CONFIG.set(config).is_ok(),
        "run this test alone"
    );
    db::migrate(database.clone(), None).await.unwrap();
    db::init_pool(&database, 4).await.unwrap();

    let peer = Arc::new(Peer {
        origin,
        public_key: instance::InstanceActor::get()
            .await
            .unwrap()
            .keys
            .public_key
            .clone(),
        mode,
        requests: AtomicUsize::new(0),
    });
    let app = Router::new()
        .route("/objects/{path}", get(document))
        .route("/actors/parent", get(person))
        .with_state(Arc::clone(&peer));
    let task =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });
    let client = network::client(std::slice::from_ref(&peer.origin)).unwrap();

    let sender = FederatedActor {
        account_id: CHILD_AUTHOR.into(),
        uri: peer.uri("/actors/child").parse().unwrap(),
        inbox: peer.uri("/inbox").parse().unwrap(),
        followers: None,
    };
    let child_uri = peer.uri("/objects/child");
    let parent_uri = peer.uri("/objects/parent");
    let object = json!({
        "id":child_uri, "type":"Note", "attributedTo":sender.uri,
        "content":"child", "to":["https://www.w3.org/ns/activitystreams#Public"],
        "inReplyTo":parent_uri
    });

    let mut conn = db::connection().await.unwrap();
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(&sender.account_id),
            accounts::username.eq("child"),
            accounts::display_name.eq("child"),
            accounts::password_hash.eq("!"),
            accounts::host.eq(Some(
                Url::parse(&peer.origin).unwrap().authority().to_owned(),
            )),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(&sender.account_id),
            federation_actors::actor_uri.eq(sender.uri.as_str()),
            federation_actors::inbox_uri.eq(sender.inbox.as_str()),
            federation_actors::raw_json.eq(json!({})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let owner = reference::public_owner(
        &object,
        &child_uri.parse().unwrap(),
        ReferenceKind::AnnounceTarget,
    )
    .unwrap();
    reference::store(
        &mut conn,
        &sender,
        &Fetched {
            object,
            owner,
            person: None,
            featured_fence: None,
            kind: ReferenceKind::AnnounceTarget,
        },
    )
    .await
    .unwrap();
    let child_id = identity::resolve_note(&mut conn, &child_uri)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        federation_pending_replies::table
            .find(&child_id)
            .select(federation_pending_replies::parent_uri)
            .first::<String>(&mut conn)
            .await
            .unwrap(),
        parent_uri
    );
    Fixture {
        peer,
        client,
        child_id,
        task,
    }
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn indirect_reply_fetches_one_public_parent_only() {
    let f = fixture(Mode::Public).await;
    assert!(run_once(&f.client).await.unwrap());
    let mut conn = db::connection().await.unwrap();
    let parent = identity::resolve_note(&mut conn, &f.peer.uri("/objects/parent"))
        .await
        .unwrap()
        .unwrap();
    let (reply, reference_only) = notes::table
        .find(&f.child_id)
        .select((notes::reply_to, notes::reference_only))
        .first::<(Option<String>, bool)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(reply.as_deref(), Some(parent.as_str()));
    assert!(reference_only);

    let (parent_reference, parent_reply) = notes::table
        .find(&parent)
        .select((notes::reference_only, notes::reply_to))
        .first::<(bool, Option<String>)>(&mut conn)
        .await
        .unwrap();
    assert!(parent_reference);
    assert!(parent_reply.is_none());
    assert!(
        identity::resolve_note(&mut conn, &f.peer.uri("/objects/grandparent"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        federation_parent_lookups::table
            .find(f.peer.uri("/objects/grandparent"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0,
        "the parent's own missing parent must not be queued"
    );
    assert_eq!(
        AtomicUsize::load(&f.peer.requests, Ordering::SeqCst),
        2,
        "only the parent and its actor are fetched"
    );
    f.task.abort();
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn indirect_reply_rejects_nonpublic_parent() {
    assert_rejected(Mode::Private, 1).await;
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn indirect_reply_rechecks_suspension_after_fetch() {
    assert_rejected(Mode::SuspendWhileFetching, 2).await;
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn indirect_reply_rolls_back_cyclic_parent() {
    assert_rejected(Mode::Cycle, 2).await;
}

async fn assert_rejected(mode: Mode, requests: usize) {
    let f = fixture(mode).await;
    assert!(run_once(&f.client).await.unwrap());
    let mut conn = db::connection().await.unwrap();
    assert!(
        identity::resolve_note(&mut conn, &f.peer.uri("/objects/parent"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(notes::table
        .find(&f.child_id)
        .select(notes::reply_to)
        .first::<Option<String>>(&mut conn)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        AtomicUsize::load(&f.peer.requests, Ordering::SeqCst),
        requests
    );
    f.task.abort();
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn deleted_indirect_reply_never_fetches_parent() {
    let f = fixture(Mode::Public).await;
    let mut conn = db::connection().await.unwrap();
    diesel::update(notes::table.find(&f.child_id))
        .set(notes::deleted_at.eq(Some(chrono::Utc::now())))
        .execute(&mut conn)
        .await
        .unwrap();
    drop(conn);
    assert!(run_once(&f.client).await.unwrap());
    assert_eq!(AtomicUsize::load(&f.peer.requests, Ordering::SeqCst), 0);
    f.task.abort();
}
