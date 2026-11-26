use super::*;
use clap::Parser;
use diesel_async::AsyncConnection;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn edits_keep_prior_routes_and_deletes_keep_original_inboxes() {
    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from(["test", "--federation-enabled"])
    });
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values([
            ("edit_sender", "Sender", None),
            ("edit_stays", "Stays", Some("peer.example")),
            ("edit_moved", "Moved", Some("peer.example")),
            ("edit_new", "New", Some("peer.example")),
        ]
        .iter()
        .map(|(id, name, host)| {
            (
                accounts::id.eq(*id),
                accounts::username.eq(*id),
                accounts::display_name.eq(*name),
                accounts::password_hash.eq("!"),
                accounts::host.eq(host.map(str::to_owned)),
            )
        })
        .collect::<Vec<_>>())
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_actors::table)
        .values([
            (
                federation_actors::account_id.eq("edit_stays"),
                federation_actors::actor_uri.eq("https://peer.example/stays"),
                federation_actors::inbox_uri.eq("https://peer.example/stays/inbox"),
                federation_actors::shared_inbox_uri.eq(Some("https://peer.example/shared".to_owned())),
                federation_actors::public_key_id.eq("unused"),
                federation_actors::public_key.eq("unused"),
                federation_actors::raw_json.eq(serde_json::json!({})),
            ),
            (
                federation_actors::account_id.eq("edit_moved"),
                federation_actors::actor_uri.eq("https://peer.example/moved"),
                federation_actors::inbox_uri.eq("https://peer.example/moved/inbox"),
                federation_actors::shared_inbox_uri.eq(Option::<String>::None),
                federation_actors::public_key_id.eq("unused"),
                federation_actors::public_key.eq("unused"),
                federation_actors::raw_json.eq(serde_json::json!({})),
            ),
            (
                federation_actors::account_id.eq("edit_new"),
                federation_actors::actor_uri.eq("https://peer.example/new"),
                federation_actors::inbox_uri.eq("https://peer.example/new/inbox"),
                federation_actors::shared_inbox_uri.eq(Option::<String>::None),
                federation_actors::public_key_id.eq("unused"),
                federation_actors::public_key.eq("unused"),
                federation_actors::raw_json.eq(serde_json::json!({})),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(follows::table)
        .values([
            (
                follows::follower_id.eq("edit_stays"),
                follows::followee_id.eq("edit_sender"),
            ),
            (
                follows::follower_id.eq("edit_moved"),
                follows::followee_id.eq("edit_sender"),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("edit_note"),
            notes::author_id.eq("edit_sender"),
            notes::audience_id.eq("edit_sender"),
            notes::text.eq("original"),
            notes::is_mfm.eq(false),
            notes::visibility.eq("public"),
            notes::request_id.eq("edit_note"),
            notes::local_author.eq(true),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    enqueue_note_created(&mut conn, "edit_note").await.unwrap();
    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq("edit_new"),
            follows::followee_id.eq("edit_sender"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(federation_actors::table.find("edit_moved"))
        .set(federation_actors::inbox_uri.eq("https://peer.example/moved/new-inbox"))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(notes::table.find("edit_note"))
        .set(notes::text.eq("updated <body>"))
        .execute(&mut conn)
        .await
        .unwrap();
    let edited_at = "2026-01-02T03:04:05Z".parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    enqueue_edited(&mut conn, "edit_note", edited_at).await.unwrap();
    enqueue_note_deleted(&mut conn, "edit_note").await.unwrap();

    use federation_deliveries as sent;
    let rows = sent::table
        .filter(sent::actor_id.eq("edit_sender"))
        .order(sent::sequence)
        .select((sent::activity_uri, sent::inbox_uri, sent::public_shared, sent::activity))
        .load::<(String, String, bool, Value)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(rows.len(), 5);
    let [shared, personal, edited, deleted_first, deleted_second] = rows.as_slice() else { unreachable!() };
    assert_eq!(shared.0, identity::create_uri("edit_note", None));
    assert_eq!(shared.0, personal.0);
    assert_eq!(shared.3, personal.3);
    assert_eq!(shared.3["object"]["content"], "original");
    assert_eq!(shared.1, "https://peer.example/shared");
    assert_eq!(personal.1, "https://peer.example/moved/inbox");
    assert!(shared.2);
    assert!(!personal.2);

    assert_eq!(edited.1, shared.1);
    assert!(edited.2);
    assert_ne!(edited.0, shared.0);
    assert_eq!(edited.3["id"], edited.0);
    assert_eq!(edited.3["type"], "Update");
    assert_eq!(edited.3["object"]["id"], shared.3["object"]["id"]);
    assert_eq!(edited.3["object"]["updated"], edited_at.to_rfc3339());
    assert_eq!(edited.3["object"]["content"], "updated &lt;body&gt;");
    assert_eq!(edited.3["to"], shared.3["to"]);
    assert_eq!(edited.3["cc"], shared.3["cc"]);

    let mut delete_inboxes = [deleted_first.1.as_str(), deleted_second.1.as_str()];
    delete_inboxes.sort_unstable();
    assert_eq!(delete_inboxes, [personal.1.as_str(), shared.1.as_str()]);
    assert_eq!(deleted_first.3, deleted_second.3);
    assert_eq!(deleted_first.3["type"], "Delete");
    assert_eq!(deleted_first.3["object"]["id"], shared.3["object"]["id"]);
}
