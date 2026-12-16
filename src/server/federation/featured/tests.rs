use super::*;
use clap::Parser;

const WRITER: &str = "featured_test_writer";
const OTHER: &str = "featured_test_other";
const ACTOR: &str = "https://featured-pins.example/users/writer";

#[test]
fn featured_references_keep_order_and_never_delegate_origin() {
    let actor: Url = ACTOR.parse().unwrap();
    let featured: Url = uri(ACTOR).parse().unwrap();
    let data = json!({
        "@context": ["https://www.w3.org/ns/activitystreams", {"featured":{"@id":"http://joinmastodon.org/ns#featured","@type":"@id"}}],
        "featured": featured,
    });
    super::super::context::validate(&data).unwrap();
    assert_eq!(advertised(&data, &actor), Some(featured.clone()));
    assert!(advertised(&json!({"featured":featured,"suspended":true}), &actor).is_none());
    assert!(advertised(
        &json!({"featured":"https://featured-pins.example.evil.test/featured"}),
        &actor
    )
    .is_none());

    let data = json!({"orderedItems":[
        {"id":"https://featured-pins.example/notes/second","content":"not trusted"},
        "https://someone@featured-pins.example/notes/credentials",
        "http://featured-pins.example/notes/insecure",
        "https://featured-pins.example:444/notes/port",
        "https://featured-pins.example/notes/fragment#unsafe",
        ACTOR, featured,
        "https://featured-pins.example/notes/first",
        "https://featured-pins.example/notes/second",
        "https://unrelated.test/notes/foreign",
        "https://featured-pins.example/notes/third",
        "https://featured-pins.example/notes/fourth",
        "https://featured-pins.example/notes/fifth",
        "https://featured-pins.example/notes/not-followed"
    ]});
    let found = references(items(&data).unwrap(), &actor, &featured);
    assert_eq!(
        found.iter().map(Url::path).collect::<Vec<_>>(),
        [
            "/notes/second",
            "/notes/first",
            "/notes/third",
            "/notes/fourth",
            "/notes/fifth",
        ]
    );
    assert!(
        items(&json!({"type":"OrderedCollection","first":"https://unrelated.test/page"})).is_err()
    );
    assert!(items(&json!({"totalItems":0})).unwrap().is_empty());
}

#[test]
fn featured_references_skip_invalid_and_duplicate_entries_without_expanding_pin_count() {
    let actor: Url = ACTOR.parse().unwrap();
    let featured: Url = uri(ACTOR).parse().unwrap();
    let first = "https://featured-pins.example/notes/first";
    let mut entries = vec![json!(first)];
    entries.extend(std::iter::repeat_n(json!(first), 4 * pins::LIMIT));
    entries.extend(std::iter::repeat_n(
        json!("https://unrelated.test/notes/foreign"),
        4 * pins::LIMIT,
    ));
    for index in 1..=pins::LIMIT {
        entries.push(json!(format!(
            "https://featured-pins.example/notes/{index}"
        )));
    }

    let found = references(&entries, &actor, &featured);
    let expected: Vec<_> = std::iter::once("/notes/first".to_owned())
        .chain((1..pins::LIMIT).map(|index| format!("/notes/{index}")))
        .collect();
    assert_eq!(
        found
            .iter()
            .map(|url| url.path().to_owned())
            .collect::<Vec<_>>(),
        expected
    );
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn featured_snapshots_and_signed_deltas_cannot_resurrect_stale_pins() {
    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let collection = uri(ACTOR);
    let actor = FederatedActor {
        account_id: WRITER.into(),
        uri: ACTOR.parse().unwrap(),
        inbox: format!("{ACTOR}/inbox").parse().unwrap(),
        followers: None,
    };
    seed_actor_rows(&mut conn, &actor).await;
    remember(
        &mut conn,
        WRITER,
        &json!({"featured":collection}),
        &actor.uri,
    )
    .await
    .unwrap();

    let first = seed_note(&mut conn, "first", WRITER, "public", false).await;
    let second = seed_note(&mut conn, "second", WRITER, "home", false).await;
    let foreign = seed_note(&mut conn, "foreign", OTHER, "public", false).await;
    let private = seed_note(&mut conn, "private", WRITER, "followers", false).await;
    let deleted = seed_note(&mut conn, "deleted", WRITER, "public", true).await;
    let missing: Url = "https://featured-pins.example/notes/missing"
        .parse()
        .unwrap();

    let initial = [
        second.clone(),
        missing.clone(),
        foreign.clone(),
        first.clone(),
        private.clone(),
        deleted,
    ];
    let current = featured::table
        .find(WRITER)
        .select(featured::revision)
        .first::<String>(&mut conn)
        .await
        .unwrap();
    commit_in(&mut conn, &actor, &current, &initial, &[], false)
        .await
        .unwrap();
    expect(&mut conn, &["second", "first"]).await;
    let reordered = [first.clone(), second.clone()];
    commit_in(&mut conn, &actor, &current, &reordered, &[], true)
        .await
        .unwrap();
    expect(&mut conn, &["first", "second"]).await;

    let add = json!({"type":"Add", "target":collection});
    let remove = json!({"type":"Remove", "target":collection});
    let unopened = Resolution::default();
    assert!(change(
        &mut conn,
        &actor,
        &add,
        foreign.as_str(),
        "unused",
        unopened
    )
    .await
    .is_err());
    assert!(change(
        &mut conn,
        &actor,
        &add,
        private.as_str(),
        "unused",
        unopened
    )
    .await
    .is_err());
    assert!(change(
        &mut conn,
        &actor,
        &add,
        "https://other.example/notes/cross-origin",
        "unused",
        unopened
    )
    .await
    .unwrap_err()
    .downcast_ref::<Missing>()
    .is_none());

    let old = featured::table
        .find(WRITER)
        .select(featured::revision)
        .first::<String>(&mut conn)
        .await
        .unwrap();
    let seen = removal_fence(&mut conn, &actor, missing.as_str())
        .await
        .unwrap();
    let remove_id = "https://featured-pins.example/activities/remove";
    diesel::insert_into(receipts::table)
        .values((
            receipts::activity_uri.eq(remove_id),
            receipts::actor_id.eq(WRITER),
            receipts::digest.eq("verified-receipt"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    change(
        &mut conn,
        &actor,
        &remove,
        missing.as_str(),
        remove_id,
        unopened,
    )
    .await
    .unwrap();

    commit_in(&mut conn, &actor, &old, &[second], &[], true)
        .await
        .unwrap();
    expect(&mut conn, &["first", "second"]).await;
    assert_eq!(
        seed_note(&mut conn, "missing", WRITER, "home", false).await,
        missing
    );
    let resolved = [Fetched {
        kind: ReferenceKind::FeaturedPost,
        object: json!({"id":missing}),
        owner: actor.uri.clone(),
        person: None,
        featured_fence: Some(seen),
    }];
    let resumed = Resolution {
        notes: &resolved,
        attempted: &[ReferenceKind::FeaturedPost],
        authorization: None,
    };
    change(&mut conn, &actor, &add, missing.as_str(), "unused", resumed)
        .await
        .unwrap();
    expect(&mut conn, &["first", "second"]).await;

    change(
        &mut conn,
        &actor,
        &add,
        missing.as_str(),
        "unused",
        unopened,
    )
    .await
    .unwrap();
    change(&mut conn, &actor, &add, first.as_str(), "unused", unopened)
        .await
        .unwrap();
    expect(&mut conn, &["missing", "first", "second"]).await;
}

async fn seed_actor_rows(conn: &mut AsyncPgConnection, actor: &FederatedActor) {
    diesel::insert_into(accounts::table)
        .values([WRITER, OTHER].map(|id| {
            (
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
                accounts::host.eq("featured-pins.example"),
            )
        }))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(WRITER),
            federation_actors::actor_uri.eq(actor.uri.as_str()),
            federation_actors::inbox_uri.eq(actor.inbox.as_str()),
            federation_actors::raw_json.eq(json!({})),
        ))
        .execute(conn)
        .await
        .unwrap();
}

async fn seed_note(
    conn: &mut AsyncPgConnection,
    short: &str,
    author: &str,
    visibility: &str,
    deleted: bool,
) -> Url {
    let uri: Url = format!("https://featured-pins.example/notes/{short}")
        .parse()
        .unwrap();
    let note_id = format!("featured_pin_{short}");
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(&note_id),
            notes::author_id.eq(author),
            notes::audience_id.eq(author),
            notes::visibility.eq(visibility),
            notes::local_author.eq(false),
            notes::deleted_at.eq(deleted.then(chrono::Utc::now)),
            notes::text.eq("Test"),
            notes::request_id.eq(&note_id),
        ))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(federation_objects::table)
        .values((
            federation_objects::object_uri.eq(uri.as_str()),
            federation_objects::actor_id.eq(author),
            federation_objects::note_id.eq(&note_id),
            federation_objects::raw_json.eq(json!({})),
        ))
        .execute(conn)
        .await
        .unwrap();
    uri
}

async fn expect(conn: &mut AsyncPgConnection, expected: &[&str]) {
    let ids = pins::ordered_ids(conn, WRITER).await.unwrap();
    assert_eq!(
        ids.iter()
            .map(|id| id.strip_prefix("featured_pin_").unwrap())
            .collect::<Vec<_>>(),
        expected
    );
}
