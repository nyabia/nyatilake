use super::attribution::ap_license;
use super::*;
use crate::server::schema::{
    accounts, custom_emojis, federation_actors, federation_objects, misskey_emoji_assets, notes,
    remote_reaction_emojis,
};
use diesel_async::AsyncConnection;

#[test]
fn preview_route_stays_same_origin() {
    assert_eq!(
        preview_route("Peer.Example", "cat"),
        "/known-remote-emoji-icons/Peer.Example/cat"
    );
}

#[test]
fn page_cursor_shape_is_validated() {
    assert_eq!(parse_cursor("", true), Some(PageCursor::default()));
    assert_eq!(
        parse_cursor("127.0.0.1:8081/cat_1", false),
        Some(PageCursor {
            rank: None,
            key: "127.0.0.1:8081/cat_1"
        })
    );
    assert_eq!(
        parse_cursor("2/127.0.0.1:8081/cat_1", true),
        Some(PageCursor {
            rank: Some(2),
            key: "127.0.0.1:8081/cat_1"
        })
    );
    assert!(parse_cursor("peer.example/cat", true).is_none());
    assert!(parse_cursor("2/peer.example/cat", false).is_none());
    assert!(parse_cursor("5/peer.example/cat", true).is_none());
    assert!(parse_cursor("02/peer.example/cat", true).is_none());
    assert!(parse_cursor("2/peer.example/cat-dog", true).is_none());
    for invalid in ["peer.example", "Peer.Example/cat", "peer.example/", "/cat"] {
        assert!(parse_cursor(invalid, false).is_none());
    }
}

#[test]
fn hosts_are_normalized_and_names_validated() {
    assert_eq!(
        clean_host(" Peer.Example ").as_deref(),
        Some("peer.example")
    );
    assert_eq!(
        clean_host("peer.example:8081").as_deref(),
        Some("peer.example:8081")
    );
    assert_eq!(clean_host(""), None);
    assert_eq!(clean_host("peer/example"), None);
    assert!(require_name("cat_1").is_ok());
    assert!(require_name("cat-dog").is_err());
    assert!(require_name("").is_err());
}

#[test]
fn activitypub_license_uses_exact_tag_and_first_declaration() {
    let document = serde_json::json!({"tag": [
        {"type":"Emoji","name":":cat:","icon":{"type":"Image","url":"https://cdn.example/cat.png"},
            "_misskey_license":{"freeText":"  attribution  "}},
        {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://elsewhere.example/cat.png"},
            "_misskey_license":{"freeText":"wrong source"}},
        {"type":"Emoji","name":"unlicensed","icon":{"type":"Image","url":"https://cdn.example/cat.png"},
            "_misskey_license":{"freeText":null}}
    ]});
    let icon = "https://cdn.example/cat.png";
    assert_eq!(
        ap_license(&document, "cat", icon).as_deref(),
        Some("attribution")
    );
    assert_eq!(
        ap_license(&document, "cat", "https://elsewhere.example/cat.png"),
        None
    );
    assert_eq!(ap_license(&document, "dog", icon), None);
    assert_eq!(ap_license(&document, "unlicensed", icon), None);
    let single_tag = serde_json::json!({"tag": &document["tag"][0]});
    assert_eq!(
        ap_license(&single_tag, "cat", icon).as_deref(),
        Some("attribution")
    );
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn canonical_retained_sources_page_and_keep_destination_separate() {
    use clap::Parser;
    use misskey_emoji_assets as e;
    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from([
            "test",
            "--federation-test-origins",
            "http://127.0.0.1:8081",
        ])
    });
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    diesel::insert_into(accounts::table)
        .values(
            [
                ("kr_peer", "kr", Some("peer.example")),
                ("kr_peer2", "kr2", Some("peer2.example")),
                ("kr_fixture", "fx", Some("127.0.0.1:8081")),
            ]
            .map(|(id, username, host)| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(username),
                    accounts::display_name.eq(username),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(host),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    // Two hosts publish the same shortcode; the legacy rows carry the
    // editable metadata an import form needs.
    diesel::insert_into(e::table)
        .values(
            [
                (
                    "kr_cat_1",
                    "cat",
                    "peer.example",
                    "https://peer.example/emoji/cat.png",
                    Some("cats"),
                    vec!["neko".to_owned()],
                    Some("CC-BY 4.0"),
                    false,
                    true,
                    vec!["artist".to_owned()],
                ),
                (
                    "kr_cat_2",
                    "cat",
                    "peer2.example",
                    "https://peer2.example/emoji/cat.png",
                    None,
                    Vec::<String>::new(),
                    None,
                    true,
                    false,
                    Vec::<String>::new(),
                ),
                (
                    "kr_fx_cat",
                    "cat",
                    "127.0.0.1:8081",
                    "http://127.0.0.1:8081/emoji/cat.png",
                    Some("fixture"),
                    Vec::<String>::new(),
                    None,
                    false,
                    false,
                    Vec::<String>::new(),
                ),
            ]
            .map(
                |(
                    old_id,
                    name,
                    host,
                    url,
                    category,
                    aliases,
                    license,
                    sensitive,
                    local_only,
                    roles,
                )| {
                    (
                        e::old_id.eq(old_id),
                        e::name.eq(name),
                        e::host.eq(host),
                        e::original_url.eq(url),
                        e::category.eq(category),
                        e::aliases.eq(aliases),
                        e::license.eq(license),
                        e::sensitive.eq(sensitive),
                        e::local_only.eq(local_only),
                        e::allowed_roles.eq(roles),
                    )
                },
            ),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    // A reaction icon and live tags must not override the legacy source,
    // and a tag-only pair is still catalogued.
    diesel::insert_into(remote_reaction_emojis::table)
        .values(
            [
                (
                    "kr_react_cat",
                    ":cat@peer.example:",
                    "https://cdn.example/reaction-cat.gif",
                ),
                (
                    "kr_react_dog",
                    ":dog@peer.example:",
                    "https://cdn.example/reaction-dog.png",
                ),
            ]
            .map(|(id, key, url)| {
                (
                    remote_reaction_emojis::reaction_key.eq(key),
                    remote_reaction_emojis::icon_id.eq(id),
                    remote_reaction_emojis::icon_url.eq(url),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq("kr_peer"),
            federation_actors::actor_uri.eq("https://peer.example/actor"),
            federation_actors::inbox_uri.eq("https://peer.example/inbox"),
            federation_actors::public_key_id.eq("https://peer.example/actor#key"),
            federation_actors::public_key.eq("key"),
            federation_actors::raw_json.eq(serde_json::json!({"tag":[
                {"type":"Emoji","name":"bird","icon":{"type":"Image","url":"https://peer.example/emoji/bird.png"}},
                {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://peer.example/emoji/other-cat.png"}},
                {"type":"Emoji","name":"dog","icon":{"type":"Image","url":"https://cdn.example/new.png"},
                    "_misskey_license":{"freeText":"Wrong dog attribution"}}
            ]})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    // A followers-only note still contributes its public Emoji tags: the
    // catalog lists the emoji's own reach, never the note or audience.
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("kr_note"),
            notes::author_id.eq("kr_peer"),
            notes::audience_id.eq("kr_peer"),
            notes::text.eq(":fish: :cat:"),
            notes::visibility.eq("followers"),
            notes::request_id.eq("https://peer.example/notes/1"),
            notes::local_author.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_objects::table)
        .values((
            federation_objects::object_uri.eq("https://peer.example/notes/1"),
            federation_objects::note_id.eq("kr_note"),
            federation_objects::actor_id.eq("kr_peer"),
            federation_objects::raw_json.eq(serde_json::json!({"tag":[
                // Duplicate tags for one shortcode must resolve to the
                // first declaration instead of updating the same key twice.
                {"type":"Emoji","name":"fish","icon":{"type":"Image","url":"https://peer.example/emoji/fish.png"},"_misskey_license":{"freeText":"Fish attribution"}},
                {"type":"Emoji","name":"fish","icon":{"type":"Image","url":"https://peer.example/emoji/fish-2.png"}},
                {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://peer.example/emoji/note-cat.png"}},
                // Missing URL: skipped, not a NOT NULL violation.
                {"type":"Emoji","name":"ghost","icon":{"type":"Image"}}
            ]})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let page = load_page(&mut conn, PageCursor::default(), None)
        .await
        .unwrap();
    let pairs: Vec<_> = page
        .items
        .iter()
        .map(|i| (i.host.as_str(), i.name.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("127.0.0.1:8081", "cat"),
            ("peer.example", "bird"),
            ("peer.example", "cat"),
            ("peer.example", "dog"),
            ("peer.example", "fish"),
            ("peer2.example", "cat"),
        ]
    );
    assert!(page.next_cursor.is_none());
    // The duplicate `fish` tag keeps the first icon and `ghost` is absent.
    assert!(!page.items.iter().any(|i| i.name == "ghost"));
    assert_eq!(
        source_url(&mut conn, "peer.example", "fish")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "https://peer.example/emoji/fish.png"
    );
    let cat = &page.items[2];
    assert_eq!(cat.category.as_deref(), Some("cats"));
    assert_eq!(
        cat.preview_url.as_deref(),
        Some("/known-remote-emoji-icons/peer.example/cat")
    );
    // A loopback source is previewed only when the fixture origin is
    // configured; either way the route stays same-origin when offered.
    if let Some(preview) = page.items[0].preview_url.as_deref() {
        assert_eq!(preview, "/known-remote-emoji-icons/127.0.0.1:8081/cat");
    }

    let draft = detail_for(&mut conn, "peer.example", "peer.example/cat")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(draft.name, "cat");
    assert_eq!(draft.url, "https://peer.example/emoji/cat.png");
    assert_eq!(draft.category.as_deref(), Some("cats"));
    assert_eq!(draft.aliases, ["neko"]);
    assert_eq!(draft.license.as_deref(), Some("CC-BY 4.0"));
    assert!(draft.local_only && !draft.sensitive);
    assert_eq!(draft.allowed_roles, ["artist"]);
    diesel::update(e::table.find("kr_cat_2"))
        .set(e::public_url.eq("https://archive.example/mirrored-cat.png"))
        .execute(&mut conn)
        .await
        .unwrap();
    let other = detail_for(&mut conn, "peer2.example", "peer2.example/cat")
        .await
        .unwrap()
        .unwrap();
    assert!(other.sensitive);
    assert!(other.license.is_none());
    assert_eq!(other.url, "https://peer2.example/emoji/cat.png");
    assert_eq!(
        source_url(&mut conn, "peer2.example", "cat")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "https://archive.example/mirrored-cat.png",
    );
    let fish = detail_for(&mut conn, "peer.example", "peer.example/fish")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fish.license.as_deref(), Some("Fish attribution"));
    diesel::update(federation_objects::table.find("https://peer.example/notes/1"))
        .set(federation_objects::raw_json.eq(serde_json::json!({"tag":[
            {"type":"Emoji","name":"fish","icon":{"type":"Image","url":"https://peer.example/emoji/fish.png"},
                "_misskey_license":{"freeText":null}},
            {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://peer.example/emoji/note-cat.png"}}
        ]})))
        .execute(&mut conn)
        .await
        .unwrap();
    let fish = detail_for(&mut conn, "peer.example", "peer.example/fish")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fish.license.as_deref(), Some("Fish attribution"));

    let icon = "https://cdn.example/reaction-dog.png";
    let retained = retain_license(
        &mut conn,
        "peer.example/dog",
        icon,
        "Dog attribution".to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(retained, "Dog attribution");
    let dog = detail_for(&mut conn, "peer.example", "peer.example/dog")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dog.license.as_deref(), Some("Dog attribution"));
    diesel::update(federation_actors::table.find("kr_peer"))
        .set(federation_actors::raw_json.eq(serde_json::json!({"tag":[
            {"type":"Emoji","name":"bird","icon":{"type":"Image","url":"https://peer.example/emoji/bird.png"}},
            {"type":"Emoji","name":"dog","icon":{"type":"Image","url":icon},
                "_misskey_license":{"freeText":"New dog attribution"}}
        ]})))
        .execute(&mut conn)
        .await
        .unwrap();
    let dog = detail_for(&mut conn, "peer.example", "peer.example/dog")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dog.license.as_deref(), Some("New dog attribution"));
    assert_eq!(
        cached_license(&mut conn, "peer.example/dog", icon)
            .await
            .unwrap()
            .as_deref(),
        Some("New dog attribution")
    );
    assert!(cached_license(&mut conn, "peer2.example/dog", icon)
        .await
        .unwrap()
        .is_none());
    assert!(cached_license(&mut conn, "peer.example/cat", icon)
        .await
        .unwrap()
        .is_none());
    assert!(
        cached_license(&mut conn, "peer.example/dog", "https://cdn.example/new.png")
            .await
            .unwrap()
            .is_none()
    );

    // The stored source, never a draft URL, resolves the import.
    let url = source_url(&mut conn, "peer.example", "cat")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(url.as_str(), "https://peer.example/emoji/cat.png");
    assert_eq!(
        source_url(&mut conn, "peer.example", "dog")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "https://cdn.example/reaction-dog.png"
    );
    assert!(source_url(&mut conn, "peer.example", "missing")
        .await
        .unwrap()
        .is_none());

    // Search by shortcode, server, and alias; pagination is deterministic.
    let search = load_page(&mut conn, PageCursor::default(), Some("neko"))
        .await
        .unwrap();
    assert_eq!(search.items.len(), 1);
    assert_eq!(search.items[0].host, "peer.example");
    let by_host = load_page(&mut conn, PageCursor::default(), Some("peer2.example"))
        .await
        .unwrap();
    assert_eq!(by_host.items.len(), 1);
    assert_eq!(by_host.items[0].name, "cat");
    let none = load_page(&mut conn, PageCursor::default(), Some("absent"))
        .await
        .unwrap();
    assert!(none.items.is_empty());

    let names: Vec<_> = (0..40).map(|i| format!("page_{i:02}")).collect();
    let assets = names
        .iter()
        .map(|name| (name.as_str(), "peer2.example", Vec::<&str>::new()))
        .chain([
            ("Page", "z.example", vec![]),
            ("xpage_yes", "a.example", vec!["Page"]),
            ("zpagex", "a.example", vec![]),
            ("alias", "page.example", vec!["Page", "50%"]),
            ("host_only", "page.example", vec![]),
        ]);
    diesel::insert_into(e::table)
        .values(
            assets
                .map(|(name, host, aliases)| {
                    (
                        e::old_id.eq(format!("kr_{name}")),
                        e::name.eq(name),
                        e::host.eq(host),
                        e::original_url.eq(format!("https://{host}/emoji/{name}.png")),
                        e::aliases.eq(aliases),
                        e::allowed_roles.eq(Vec::<String>::new()),
                        e::sensitive.eq(false),
                        e::local_only.eq(false),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    let first = load_page(&mut conn, PageCursor::default(), Some("PAGE"))
        .await
        .unwrap();
    assert!(first
        .items
        .iter()
        .map(|i| i.name.as_str())
        .eq(std::iter::once("Page").chain(names[..39].iter().map(String::as_str))));
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor, "1/peer2.example/page_38");
    let tail = load_page(
        &mut conn,
        parse_cursor(&cursor, true).unwrap(),
        Some("PAGE"),
    )
    .await
    .unwrap();
    // We must not drop worse ranks whose keys sort before the cursor.
    assert!(tail.items.iter().map(|i| i.name.as_str()).eq([
        "page_39",
        "xpage_yes",
        "zpagex",
        "alias",
        "host_only",
    ]));
    assert!(tail.next_cursor.is_none());

    let first = load_page(&mut conn, PageCursor::default(), Some("page_"))
        .await
        .unwrap();
    assert!(first
        .items
        .iter()
        .map(|i| i.name.as_str())
        .eq(names.iter().map(String::as_str)));
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor, "1/peer2.example/page_39");
    let tail = load_page(
        &mut conn,
        parse_cursor(&cursor, true).unwrap(),
        Some("page_"),
    )
    .await
    .unwrap();
    assert!(tail.items.iter().map(|i| i.name.as_str()).eq(["xpage_yes"]));
    assert!(tail.next_cursor.is_none());
    let percent = load_page(&mut conn, PageCursor::default(), Some("%"))
        .await
        .unwrap();
    assert!(percent.items.iter().map(|i| i.name.as_str()).eq(["alias"]));

    let browse = load_page(&mut conn, PageCursor::default(), None)
        .await
        .unwrap();
    let cursor = browse.next_cursor.unwrap();
    assert_eq!(cursor, "peer2.example/page_29");
    let tail = load_page(&mut conn, parse_cursor(&cursor, false).unwrap(), None)
        .await
        .unwrap();
    assert!(tail
        .items
        .iter()
        .map(|i| i.name.as_str())
        .eq(names[30..].iter().map(String::as_str).chain(["Page"])));

    // Local collisions are never overwritten by an import.
    diesel::insert_into(custom_emojis::table)
        .values((
            custom_emojis::name.eq("rc_local_collision"),
            custom_emojis::mime_type.eq("image/png"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        super::super::storage::ensure_name_free(&mut conn, "rc_local_collision")
            .await
            .is_err()
    );
    assert!(super::super::storage::ensure_name_free(&mut conn, "dog")
        .await
        .is_ok());

    // Deleting the note withdraws its note-tag-only rows but keeps the
    // legacy/reaction sources for the same pairs.
    diesel::update(notes::table.find("kr_note"))
        .set(notes::deleted_at.eq(diesel::dsl::now))
        .execute(&mut conn)
        .await
        .unwrap();
    let after_delete = load_page(&mut conn, PageCursor::default(), Some("fish"))
        .await
        .unwrap();
    assert!(after_delete.items.is_empty());
    assert_eq!(
        source_url(&mut conn, "peer.example", "cat")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "https://peer.example/emoji/cat.png"
    );

    // Suspending the author withdraws its actor tags and note tags, while
    // the reaction icon for the same pair survives.
    diesel::update(accounts::table.find("kr_peer"))
        .set(accounts::is_suspended.eq(true))
        .execute(&mut conn)
        .await
        .unwrap();
    let suspended = load_page(&mut conn, PageCursor::default(), Some("bird"))
        .await
        .unwrap();
    assert!(suspended.items.is_empty());
    // A reaction icon carries no account, so it survives suspension.
    assert_eq!(
        load_page(&mut conn, PageCursor::default(), Some("dog"))
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        source_url(&mut conn, "peer.example", "cat")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "https://peer.example/emoji/cat.png"
    );
}
