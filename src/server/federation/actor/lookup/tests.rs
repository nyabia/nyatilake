use super::*;
use crate::server::accounts::UserRow;
use crate::server::schema::{blocks, federation_domain_rules, site_settings};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::oneshot;

fn target(input: &str) -> Arc<Target> {
    Arc::new(Target::parse(input, &[]).unwrap())
}

#[tokio::test]
async fn actor_lookup_same_target_shares_network_slot_after_first_waiter_drops() {
    for (input, equivalent) in [
        (
            "https://peer.example/users/alice",
            "https://PEER.EXAMPLE:443/users/alice",
        ),
        ("@alice@peer.example", "alice@PEER.EXAMPLE:443"),
    ] {
        static REGISTRY: LazyLock<Flights> = LazyLock::new(Flights::default);
        let slots = Arc::new(Semaphore::new(1));
        let attempts = Arc::new(AtomicUsize::new(0));
        let (release, held) = oneshot::channel();
        let start = |_: Arc<Target>| {
            let slots = Arc::clone(&slots);
            let attempts = Arc::clone(&attempts);
            async move {
                let _permit = slots.try_acquire().map_err(|_| BUSY)?;
                attempts.fetch_add(1, Ordering::SeqCst);
                held.await.unwrap();
                Ok(Arc::new(ActorIdentity {
                    account_id: "alice".into(),
                    uri: "https://peer.example/users/alice".parse().unwrap(),
                }))
            }
            .boxed()
        };
        let first = REGISTRY.join(target(input), start).unwrap();
        let mut waiting = Box::pin(first.wait());
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        let followers: Vec<_> = (0..12)
            .map(|_| {
                REGISTRY
                    .join(target(equivalent), |_| async { Err(BUSY) }.boxed())
                    .unwrap()
            })
            .collect();
        drop(waiting);
        drop(first);
        release.send(()).unwrap();
        for follower in followers {
            assert_eq!(follower.wait().await.unwrap().account_id, "alice");
        }
        assert_eq!(AtomicUsize::load(&attempts, Ordering::SeqCst), 1);
        assert!(slots.try_acquire().is_ok());
    }
}

#[tokio::test]
async fn actor_lookup_last_cancel_releases_slot_and_registry_capacity() {
    static REGISTRY: LazyLock<Flights> = LazyLock::new(Flights::default);
    let slots = Arc::new(Semaphore::new(1));
    let first = REGISTRY
        .join(target("alice@peer.example"), |_| {
            let slots = Arc::clone(&slots);
            async move {
                let _permit = slots.try_acquire().map_err(|_| BUSY)?;
                std::future::pending::<FlightResult>().await
            }
            .boxed()
        })
        .unwrap();
    let mut waiting = Box::pin(first.wait());
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    let other_flights: Vec<_> = (1..MAX_FLIGHTS)
        .map(|i| {
            REGISTRY
                .join(target(&format!("member{i}@peer.example")), |_| {
                    std::future::pending().boxed()
                })
                .unwrap()
        })
        .collect();
    let replacement = || {
        REGISTRY.join(target("ALICE@peer.example"), |_| {
            let slots = Arc::clone(&slots);
            async move {
                let _permit = slots.try_acquire().map_err(|_| BUSY)?;
                Err(RETRY)
            }
            .boxed()
        })
    };
    assert!(matches!(replacement(), Err(BUSY)));
    drop(waiting);
    drop(first);
    assert_eq!(replacement().unwrap().wait().await.unwrap_err(), RETRY);
    drop(other_flights);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn actor_lookup_freshness_binding_and_visibility_are_independent() {
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::update(site_settings::table)
        .set(site_settings::federation_mode.eq("all"))
        .execute(&mut conn)
        .await
        .unwrap();
    let uri: Url = "https://actor-lookup.example/users/alice".parse().unwrap();
    let person = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "type": "Person", "id": uri,
        "preferredUsername": "alice", "inbox": "https://actor-lookup.example/inbox",
        "publicKey": {"id":"https://actor-lookup.example/users/alice#main-key", "owner":uri, "publicKeyPem":"fixture"},
    });
    let actor = store_person_in(&mut conn, &person, &uri).await.unwrap();
    let direct = Target::Url(uri.clone());
    let alias = Target::Handle(Handle::parse("alice@alias-lookup.example", &[]).unwrap());
    let Target::Handle(handle) = &alias else {
        unreachable!()
    };
    assert_eq!(
        cached(&mut conn, &direct)
            .await
            .unwrap()
            .unwrap()
            .account_id,
        actor.account_id
    );
    assert!(cached(&mut conn, &alias).await.unwrap().is_none());
    remember_handle(&mut conn, handle, &actor.uri, "alice")
        .await
        .unwrap();
    let candidate = cached(&mut conn, &alias).await.unwrap().unwrap();
    assert_eq!(candidate.account_id, actor.account_id);

    for name in ["actor_lookup_reader", "actor_lookup_blocked"] {
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(name),
                accounts::username.eq(name),
                accounts::display_name.eq(name),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    diesel::insert_into(blocks::table)
        .values((
            blocks::blocker_id.eq(&actor.account_id),
            blocks::blocked_id.eq("actor_lookup_blocked"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        visible(&mut conn, &alias, &candidate, "actor_lookup_blocked").await,
        Err(NOT_VISIBLE)
    ));
    assert_eq!(
        visible(&mut conn, &alias, &candidate, "actor_lookup_reader")
            .await
            .unwrap()
            .id,
        actor.account_id
    );

    diesel::insert_into(federation_domain_rules::table)
        .values((
            federation_domain_rules::host.eq("alias-lookup.example"),
            federation_domain_rules::rule.eq("blocked"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        visible(&mut conn, &alias, &candidate, "actor_lookup_reader").await,
        Err(DENIED)
    ));
    assert!(
        visible(&mut conn, &direct, &candidate, "actor_lookup_reader")
            .await
            .is_ok()
    );
    diesel::insert_into(federation_domain_rules::table)
        .values((
            federation_domain_rules::host.eq("actor-lookup.example"),
            federation_domain_rules::rule.eq("blocked"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        visible(&mut conn, &direct, &candidate, "actor_lookup_reader").await,
        Err(DENIED)
    ));

    let old = now.into_sql::<Timestamptz>() - (FRESH_HOURS + 1).hours();
    diesel::update(handles::table.find(handle_key(handle)))
        .set(handles::verified_at.eq(old))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(cached(&mut conn, &alias).await.unwrap().is_none());
    expire_handles(&mut conn).await.unwrap();
    assert!(
        !diesel::select(diesel::dsl::exists(handles::table.find(handle_key(handle))))
            .get_result::<bool>(&mut conn)
            .await
            .unwrap()
    );
    assert!(cached(&mut conn, &direct).await.unwrap().is_some());
    remember_handle(&mut conn, handle, &actor.uri, "alice")
        .await
        .unwrap();

    diesel::update(federation_actors::table.find(&actor.account_id))
        .set(federation_actors::fetched_at.eq(old))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(cached(&mut conn, &direct).await.unwrap().is_none());
    assert!(cached(&mut conn, &alias).await.unwrap().is_none());
    let mut renamed = person;
    renamed["preferredUsername"] = "renamed".into();
    store_person_in(&mut conn, &renamed, &uri).await.unwrap();
    assert!(cached(&mut conn, &direct).await.unwrap().is_some());
    assert!(cached(&mut conn, &alias).await.unwrap().is_none());

    // This is the shape of an imported Misskey snapshot, not a verified Person.
    diesel::update(federation_actors::table.find(&actor.account_id))
        .set(federation_actors::raw_json.eq(json!({"manuallyApprovesFollowers": true})))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(cached(&mut conn, &direct).await.unwrap().is_none());
}

#[tokio::test]
#[ignore = "run alone against a fresh isolated NYATILAKE_TEST_DATABASE_URL"]
async fn actor_lookup_resolves_and_caches_only_confirmed_split_domain_handles() {
    use clap::Parser;
    use dioxus::server::axum::{
        extract::{Path, Query, State},
        http::{header, StatusCode},
        routing::get,
        Json, Router,
    };
    use serde_json::Value;

    struct Peers {
        names: Url,
        actor_origin: Url,
        public_key: String,
        alias_queries: AtomicUsize,
        actor_queries: AtomicUsize,
        actor_documents: AtomicUsize,
    }
    impl Peers {
        fn handle(&self, name: &str) -> String {
            format!("{name}@{}", authority(&self.names))
        }

        fn actor(&self, name: &str) -> Url {
            self.actor_origin.join(&format!("actors/{name}")).unwrap()
        }

        fn descriptor(&self, resource: &str, actor_side: bool) -> Result<Json<Value>, StatusCode> {
            let (name, host) = resource
                .strip_prefix("acct:")
                .and_then(|acct| acct.split_once('@'))
                .ok_or(StatusCode::NOT_FOUND)?;
            let origin = if actor_side {
                &self.actor_origin
            } else {
                &self.names
            };
            if host != authority(origin) || !matches!(name, "claim" | "backlink" | "unbound") {
                return Err(StatusCode::NOT_FOUND);
            }
            let mut doc = json!({"subject":resource, "links":[{
                "rel":"self", "type":"application/activity+json", "href":self.actor(name)
            }]});
            if actor_side && name == "backlink" {
                doc["aliases"] = json!([format!("acct:{}", self.handle(name))]);
            }
            Ok(Json(doc))
        }
    }

    #[derive(serde::Deserialize)]
    struct Resource {
        resource: String,
    }

    let database =
        std::env::var("NYATILAKE_TEST_DATABASE_URL").expect("isolated PostgreSQL URL required");
    assert!(
        Url::parse(&database).is_ok_and(|url| {
            matches!(url.scheme(), "postgres" | "postgresql")
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        }),
        "use an isolated loopback PostgreSQL database"
    );
    let names = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let actors = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peers = Arc::new(Peers {
        names: format!("http://{}", names.local_addr().unwrap())
            .parse()
            .unwrap(),
        actor_origin: format!("http://{}", actors.local_addr().unwrap())
            .parse()
            .unwrap(),
        public_key: crate::server::federation::instance::KeyPair::generate()
            .await
            .unwrap()
            .public_key,
        alias_queries: AtomicUsize::new(0),
        actor_queries: AtomicUsize::new(0),
        actor_documents: AtomicUsize::new(0),
    });
    let origins = format!(
        "{},{}",
        peers.names.origin().ascii_serialization(),
        peers.actor_origin.origin().ascii_serialization()
    );
    let config = crate::server::config::Config::parse_from([
        "test",
        "--database-url",
        &database,
        "--public-url",
        "https://actor-lookup-local.example",
        "--federation-enabled",
        "--federation-test-origins",
        &origins,
    ]);
    config.validate().unwrap();
    assert!(
        crate::server::CONFIG.set(config).is_ok(),
        "run this test alone"
    );
    db::migrate(database.clone(), None).await.unwrap();
    db::init_pool(&database, 4).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    let viewer = uuid::Uuid::now_v7().simple().to_string();
    let user = diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(&viewer),
            accounts::username.eq(&viewer),
            accounts::display_name.eq("Lookup reader"),
            accounts::password_hash.eq("!"),
        ))
        .returning(UserRow::as_returning())
        .get_result::<UserRow>(&mut conn)
        .await
        .unwrap();
    drop(conn);

    let name_server = Router::new()
        .route(
            "/.well-known/webfinger",
            get(
                |State(peers): State<Arc<Peers>>, Query(query): Query<Resource>| async move {
                    peers.alias_queries.fetch_add(1, Ordering::SeqCst);
                    peers.descriptor(&query.resource, false)
                },
            ),
        )
        .with_state(Arc::clone(&peers));
    let actor_server = Router::new()
        .route("/.well-known/webfinger", get(
            |State(peers): State<Arc<Peers>>, Query(query): Query<Resource>| async move {
                peers.actor_queries.fetch_add(1, Ordering::SeqCst);
                peers.descriptor(&query.resource, true)
            },
        ))
        .route("/actors/{name}", get(
            |State(peers): State<Arc<Peers>>, Path(name): Path<String>| async move {
                peers.actor_documents.fetch_add(1, Ordering::SeqCst);
                let actor = peers.actor(&name);
                let mut doc = json!({
                    "@context":"https://www.w3.org/ns/activitystreams",
                    "type":"Person", "id":actor, "preferredUsername":name,
                    "inbox":peers.actor_origin.join("inbox").unwrap(),
                    "publicKey":{"id":format!("{actor}#main-key"),"owner":actor,"publicKeyPem":peers.public_key},
                });
                if name == "claim" {
                    doc["webfinger"] = json!(format!("acct:{}", peers.handle(&name)));
                }
                ([(header::CONTENT_TYPE, "application/activity+json")], doc.to_string())
            },
        )).with_state(Arc::clone(&peers));
    let names = tokio::spawn(async move {
        dioxus::server::axum::serve(names, name_server)
            .await
            .unwrap()
    });
    let actors = tokio::spawn(async move {
        dioxus::server::axum::serve(actors, actor_server)
            .await
            .unwrap()
    });

    for name in ["claim", "backlink"] {
        let handle = peers.handle(name);
        let account = discover(&handle, &user).await.unwrap();
        assert_eq!(account.username, name);
        assert_eq!(
            account.host.as_deref(),
            Some(authority(&peers.actor_origin))
        );
        assert_eq!(discover(&handle, &user).await.unwrap().id, account.id);
        assert_eq!(
            discover(peers.actor(name).as_str(), &user)
                .await
                .unwrap()
                .id,
            account.id
        );
    }
    assert!(matches!(
        discover(&peers.handle("unbound"), &user).await,
        Err(ServerFnError::ServerError { code: 400, .. })
    ));
    let mut conn = db::connection().await.unwrap();
    let unbound = peers.actor("unbound");
    assert!(!diesel::select(diesel::dsl::exists(
        federation_actors::table.filter(federation_actors::actor_uri.eq(unbound.as_str())),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .unwrap());
    assert_eq!(AtomicUsize::load(&peers.alias_queries, Ordering::SeqCst), 3);
    assert_eq!(AtomicUsize::load(&peers.actor_queries, Ordering::SeqCst), 2);
    assert_eq!(
        AtomicUsize::load(&peers.actor_documents, Ordering::SeqCst),
        3
    );
    names.abort();
    actors.abort();
}
