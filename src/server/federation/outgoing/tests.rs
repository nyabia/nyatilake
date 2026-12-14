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
        .values(
            [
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
            .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_actors::table)
        .values([
            (
                federation_actors::account_id.eq("edit_stays"),
                federation_actors::actor_uri.eq("https://peer.example/stays"),
                federation_actors::inbox_uri.eq("https://peer.example/stays/inbox"),
                federation_actors::shared_inbox_uri
                    .eq(Some("https://peer.example/shared".to_owned())),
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
    let edited_at = "2026-01-02T03:04:05Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap();
    enqueue_edited(&mut conn, "edit_note", edited_at)
        .await
        .unwrap();
    enqueue_note_deleted(&mut conn, "edit_note").await.unwrap();

    use federation_deliveries as sent;
    let rows = sent::table
        .filter(sent::actor_id.eq("edit_sender"))
        .order(sent::sequence)
        .select((
            sent::activity_uri,
            sent::inbox_uri,
            sent::public_shared,
            sent::activity,
        ))
        .load::<(String, String, bool, Value)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(rows.len(), 5);
    let [shared, personal, edited, deleted_first, deleted_second] = rows.as_slice() else {
        unreachable!()
    };
    assert_eq!(shared.0, identity::create_uri("edit_note", None));
    assert_eq!(shared.0, personal.0);
    assert_eq!(shared.3, personal.3);
    assert_eq!(shared.3["object"]["content"], "original");
    assert!(shared.3["object"].get("tag").is_none());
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
    assert!(edited.3["@context"][1].get("blurhash").is_none());
    assert_eq!(edited.3["to"], shared.3["to"]);
    assert_eq!(edited.3["cc"], shared.3["cc"]);

    let mut delete_inboxes = [deleted_first.1.as_str(), deleted_second.1.as_str()];
    delete_inboxes.sort_unstable();
    assert_eq!(delete_inboxes, [personal.1.as_str(), shared.1.as_str()]);
    assert_eq!(deleted_first.3, deleted_second.3);
    assert_eq!(deleted_first.3["type"], "Delete");
    assert_eq!(deleted_first.3["object"]["id"], shared.3["object"]["id"]);

    use crate::server::schema::note_mentions;
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("explicit_mention"),
            notes::author_id.eq("edit_sender"),
            notes::audience_id.eq("edit_sender"),
            notes::text.eq("@edit_stays@peer.example hello"),
            notes::is_mfm.eq(true),
            notes::visibility.eq("home"),
            notes::request_id.eq("explicit_mention"),
            notes::local_author.eq(true),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(note_mentions::table)
        .values((
            note_mentions::note_id.eq("explicit_mention"),
            note_mentions::account_id.eq("edit_stays"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    use crate::server::schema::media;
    let hash = "UBL_:rOpGG-oBUNG,qRj2so|=eE1w^n4S5NH";
    diesel::insert_into(media::table)
        .values(
            [
                ("image_a", 2, None),
                ("image_b", 3, Some("00~~~~")),
                ("image_z", 1, Some(hash)),
            ]
            .map(|(id, position, blurhash)| {
                (
                    media::id.eq(id),
                    media::owner_id.eq("edit_sender"),
                    media::storage_key.eq(if id == "image_z" {
                        "objects/nested/image_z"
                    } else {
                        id
                    }),
                    media::mime_type.eq("image/webp"),
                    media::size_bytes.eq(1_i64),
                    media::alt.eq(id),
                    media::note_id.eq("explicit_mention"),
                    media::note_position.eq(position),
                    media::blurhash.eq(blurhash),
                    media::sensitive.eq(id == "image_z"),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    enqueue_note_created(&mut conn, "explicit_mention")
        .await
        .unwrap();
    let delivered = sent::table
        .filter(sent::activity_uri.eq(identity::create_uri("explicit_mention", None)))
        .filter(sent::inbox_uri.eq("https://peer.example/stays/inbox"))
        .select(sent::activity)
        .first::<Value>(&mut conn)
        .await
        .unwrap();
    let mentions = json!([{"type":"Mention","href":"https://peer.example/stays","name":"@edit_stays@peer.example"}]);
    assert_eq!(delivered["type"], "Create");
    let files = delivered["object"]["attachment"].as_array().unwrap();
    assert_eq!(
        delivered["@context"][1]["blurhash"],
        "http://joinmastodon.org/ns#blurhash"
    );
    assert_eq!(
        files
            .iter()
            .map(|f| (
                f["name"].as_str().unwrap(),
                f.get("blurhash").and_then(Value::as_str)
            ))
            .collect::<Vec<_>>(),
        [
            ("image_z", Some(hash)),
            ("image_a", None),
            ("image_b", None)
        ],
    );
    assert!(files[1..].iter().all(|file| file.get("blurhash").is_none()));
    assert_eq!(files[0]["sensitive"], true);
    assert_eq!(delivered["object"]["sensitive"], true);
    assert_eq!(delivered["object"]["tag"], mentions);
    assert!(delivered["object"]["cc"]
        .as_array()
        .unwrap()
        .contains(&json!("https://peer.example/stays")));

    // A plain reply addresses its parent author without an @handle in its text.
    diesel::update(notes::table.find("edit_note"))
        .set(notes::author_id.eq("edit_stays"))
        .execute(&mut conn)
        .await
        .unwrap();
    let mut reply = json!({"to": [], "cc": []});
    super::super::note_content::set_mentions(
        &mut conn,
        &mut reply,
        "other",
        "edit_sender",
        Some("edit_note"),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(reply["tag"], mentions);
    assert_eq!(reply["cc"], json!(["https://peer.example/stays"]));
    let mut restricted = json!({});
    super::super::note_content::set_mentions(
        &mut conn,
        &mut restricted,
        "other",
        "edit_sender",
        Some("edit_note"),
        None,
        Some("edit_new"),
    )
    .await
    .unwrap();
    assert!(restricted.get("tag").is_none());

    diesel::update(notes::table.find("explicit_mention"))
        .set((
            notes::reply_to.eq(Some("edit_note")),
            notes::reply_recipient_ids.eq(Some(vec!["edit_new".to_owned()])),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let note = read_note(&mut conn, "explicit_mention").await.unwrap();
    let targets =
        super::audience::collect(&mut conn, "explicit_mention", &note, NoteChange::Create)
            .await
            .unwrap();
    assert!(targets
        .iter()
        .any(|target| target.account_id == "edit_new" && target.explicit));
    let (_, activity) = super::activity::compose(
        &mut conn,
        "explicit_mention",
        &note,
        &targets,
        NoteChange::Create,
    )
    .await
    .unwrap();
    let (_, update) = super::activity::compose(
        &mut conn,
        "explicit_mention",
        &note,
        &targets,
        NoteChange::Edit(edited_at),
    )
    .await
    .unwrap();
    assert_eq!(
        update["@context"][1]["blurhash"],
        "http://joinmastodon.org/ns#blurhash"
    );
    assert_eq!(
        update["object"]["attachment"],
        activity["object"]["attachment"]
    );
    let expected_url = super::super::ap_media_url("image_z", "objects/nested/image_z").unwrap();
    assert_eq!(activity["object"]["attachment"][0]["url"], expected_url);
    let tags = activity["object"]["tag"].as_array().unwrap();
    for account in ["https://peer.example/new", "https://peer.example/stays"] {
        assert!(tags
            .iter()
            .any(|tag| tag["type"] == "Mention" && tag["href"] == account));
        assert!(activity["cc"].as_array().unwrap().contains(&json!(account)));
    }
    assert_eq!(activity["cc"], activity["object"]["cc"]);

    diesel::delete(note_mentions::table.filter(note_mentions::note_id.eq("explicit_mention")))
        .execute(&mut conn)
        .await
        .unwrap();
    let targets =
        super::audience::collect(&mut conn, "explicit_mention", &note, NoteChange::Create)
            .await
            .unwrap();
    let (_, activity) = super::activity::compose(
        &mut conn,
        "explicit_mention",
        &note,
        &targets,
        NoteChange::Create,
    )
    .await
    .unwrap();
    assert!(!activity["cc"]
        .as_array()
        .unwrap()
        .contains(&json!("https://peer.example/stays")));
    assert!(activity["object"]["tag"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tag| tag["href"] != "https://peer.example/stays"));

    diesel::update(notes::table.find("explicit_mention"))
        .set((
            notes::text.eq("답글"),
            notes::reply_recipient_ids.eq(None::<Vec<String>>),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let note = read_note(&mut conn, "explicit_mention").await.unwrap();
    let targets =
        super::audience::collect(&mut conn, "explicit_mention", &note, NoteChange::Create)
            .await
            .unwrap();
    assert!(targets
        .iter()
        .any(|target| target.account_id == "edit_stays" && target.explicit));
    assert!(targets
        .iter()
        .any(|target| target.account_id == "edit_new" && !target.explicit));
    let (_, activity) = super::activity::compose(
        &mut conn,
        "explicit_mention",
        &note,
        &targets,
        NoteChange::Create,
    )
    .await
    .unwrap();
    assert_eq!(activity["object"]["tag"], mentions);
    assert!(activity["cc"]
        .as_array()
        .unwrap()
        .contains(&json!("https://peer.example/stays")));
    assert!(!activity["cc"]
        .as_array()
        .unwrap()
        .contains(&json!("https://peer.example/new")));

    let mut variant = note;
    for visibility in ["public", "home", "followers", "specified"] {
        variant.visibility = visibility.to_owned();
        for change in [NoteChange::Create, NoteChange::Edit(edited_at)] {
            let (_, payload) =
                super::activity::compose(&mut conn, "explicit_mention", &variant, &targets, change)
                    .await
                    .unwrap();
            assert_eq!(payload["object"]["attachment"][0]["url"], expected_url);
        }
    }

    diesel::update(notes::table.find("explicit_mention"))
        .set(notes::reply_recipient_ids.eq(Some(Vec::<String>::new())))
        .execute(&mut conn)
        .await
        .unwrap();
    let note = read_note(&mut conn, "explicit_mention").await.unwrap();
    for private in ["specified", "followers"] {
        diesel::update(notes::table.find("edit_note"))
            .set(notes::visibility.eq(private))
            .execute(&mut conn)
            .await
            .unwrap();
        let targets =
            super::audience::collect(&mut conn, "explicit_mention", &note, NoteChange::Create)
                .await
                .unwrap();
        assert!(targets.iter().all(|recipient| !recipient.explicit));
        let (_, activity) = super::activity::compose(
            &mut conn,
            "explicit_mention",
            &note,
            &targets,
            NoteChange::Create,
        )
        .await
        .unwrap();
        assert!(activity["object"]["inReplyTo"].is_null());
        assert!(!activity["cc"]
            .as_array()
            .unwrap()
            .contains(&json!("https://peer.example/stays")));
        assert!(activity["object"]["tag"].is_null());
    }
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn reactions_reach_reactor_followers_and_undo_only_original_inboxes() {
    use crate::server::schema::{federation_local_reactions as live, federation_objects};
    use federation_deliveries as sent;

    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from(["test", "--federation-enabled"])
    });
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let actor = "rx_sender";
    let writer = "rx_writer";
    let fan = "rx_fan";
    let new_fan = "rx_new_fan";
    let author = "rx_remote_author";
    let fan_inbox = "https://fan.example/inbox";
    let new_inbox = "https://new.example/inbox";
    let author_inbox = "https://writer.example/inbox";
    let remote_uri = "https://writer.example/notes/original";
    diesel::insert_into(accounts::table)
        .values(
            [
                (actor, None),
                (writer, None),
                (fan, Some("fan.example")),
                (new_fan, Some("new.example")),
                (author, Some("writer.example")),
            ]
            .map(|(id, host)| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(host),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_actors::table)
        .values(
            [
                (fan, "https://fan.example/user", fan_inbox),
                (new_fan, "https://new.example/user", new_inbox),
                (author, "https://writer.example/user", author_inbox),
            ]
            .map(|(id, uri, inbox)| {
                (
                    federation_actors::account_id.eq(id),
                    federation_actors::actor_uri.eq(uri),
                    federation_actors::inbox_uri.eq(inbox),
                    federation_actors::public_key_id.eq("unused"),
                    federation_actors::public_key.eq("unused"),
                    federation_actors::raw_json.eq(json!({})),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(follows::table)
        .values(
            [(fan, actor), (actor, author)]
                .map(|(from, to)| (follows::follower_id.eq(from), follows::followee_id.eq(to))),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values(
            [
                ("rx_public", writer, "public", true),
                ("rx_home", author, "home", false),
                ("rx_direct", writer, "specified", true),
            ]
            .map(|(id, author, scope, local)| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq(author),
                    notes::audience_id.eq(author),
                    notes::visibility.eq(scope),
                    notes::text.eq("note"),
                    notes::request_id.eq(id),
                    notes::local_author.eq(local),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_objects::table)
        .values((
            federation_objects::note_id.eq("rx_home"),
            federation_objects::actor_id.eq(author),
            federation_objects::object_uri.eq(remote_uri),
            federation_objects::raw_json.eq(json!({})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    enqueue_reaction(&mut conn, "rx_public", actor, Some("👍"))
        .await
        .unwrap();
    assert_eq!(
        reaction_destinations(&mut conn, "rx_home", actor, Some(fan_inbox))
            .await
            .unwrap(),
        [fan_inbox]
    );
    // The receiving peer follows the reactor. Relationships between two remote accounts are unknown here.
    diesel::update(notes::table.find("rx_home"))
        .set(notes::visibility.eq("followers"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        crate::server::note_access::can_view_note_with(&mut conn, Some(actor), "rx_home")
            .await
            .unwrap()
    );
    assert!(
        !crate::server::note_access::can_view_note_with(&mut conn, Some(fan), "rx_home")
            .await
            .unwrap()
    );
    enqueue_reaction(&mut conn, "rx_home", actor, Some("👍"))
        .await
        .unwrap();
    enqueue_reaction(&mut conn, "rx_direct", actor, Some("👍"))
        .await
        .unwrap();
    let local_id: String = live::table
        .find(("rx_public", actor))
        .select(live::activity_uri)
        .first(&mut conn)
        .await
        .unwrap();
    let remote_id: String = live::table
        .find(("rx_home", actor))
        .select(live::activity_uri)
        .first(&mut conn)
        .await
        .unwrap();
    let original = sent::table
        .filter(sent::actor_id.eq(actor))
        .order((sent::sequence, sent::inbox_uri))
        .select((sent::inbox_uri, sent::activity))
        .load::<(String, Value)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(original.len(), 3);
    assert_eq!(original[0].0, fan_inbox);
    assert_eq!(
        original[0].1["object"],
        identity::note_uri("rx_public", None)
    );
    assert!(original[1..]
        .iter()
        .all(|(_, payload)| payload["object"] == remote_uri));
    let mut remote_inboxes: Vec<_> = original[1..]
        .iter()
        .map(|(inbox, _)| inbox.as_str())
        .collect();
    remote_inboxes.sort_unstable();
    assert_eq!(remote_inboxes, [fan_inbox, author_inbox]);
    assert!(original
        .iter()
        .all(|(_, payload)| payload["type"] == "Like" && payload["_misskey_reaction"] == "👍"));
    assert_eq!(
        reaction_destinations(&mut conn, "rx_home", actor, Some(fan_inbox))
            .await
            .unwrap(),
        [fan_inbox]
    );
    assert!(
        reaction_destinations(&mut conn, "rx_home", actor, Some(new_inbox))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reaction_destinations(&mut conn, "rx_direct", actor, Some(fan_inbox))
            .await
            .unwrap()
            .is_empty()
    );

    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(author), blocks::blocked_id.eq(fan)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        reaction_destinations(&mut conn, "rx_home", actor, Some(fan_inbox))
            .await
            .unwrap()
            .is_empty()
    );
    diesel::delete(blocks::table.find((author, fan)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        record_reaction_attempt(&mut conn, "rx_public", actor, &local_id, fan_inbox)
            .await
            .unwrap()
    );
    for inbox in [fan_inbox, author_inbox] {
        assert!(
            record_reaction_attempt(&mut conn, "rx_home", actor, &remote_id, inbox)
                .await
                .unwrap()
        );
    }
    // Simulate expired terminal job history and a changed following graph.
    diesel::delete(sent::table.filter(sent::activity_uri.eq(&local_id)))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(follows::table.find((fan, actor)))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq(new_fan),
            follows::followee_id.eq(actor),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        reaction_destinations(&mut conn, "rx_public", actor, Some(fan_inbox))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reaction_destinations(&mut conn, "rx_home", actor, Some(fan_inbox))
            .await
            .unwrap()
            .is_empty()
    );
    enqueue_reaction(&mut conn, "rx_public", actor, Some("🎉"))
        .await
        .unwrap();
    enqueue_reaction(&mut conn, "rx_home", actor, None)
        .await
        .unwrap();
    let rows = sent::table
        .filter(sent::actor_id.eq(actor))
        .filter(sent::activity_uri.ne(&remote_id))
        .order(sent::sequence)
        .select((sent::inbox_uri, sent::activity))
        .load::<(String, Value)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(rows[0].0, fan_inbox);
    assert_eq!(rows[0].1["type"], "Undo");
    assert_eq!(rows[0].1["object"]["id"], local_id);
    assert_eq!(rows[1].0, new_inbox);
    assert_eq!(rows[1].1["content"], "🎉");
    let mut undo_inboxes: Vec<_> = rows[2..]
        .iter()
        .map(|(inbox, payload)| {
            assert_eq!(payload["type"], "Undo");
            assert_eq!(payload["object"]["id"], remote_id);
            inbox.as_str()
        })
        .collect();
    undo_inboxes.sort_unstable();
    assert_eq!(undo_inboxes, [fan_inbox, author_inbox]);
    assert!(live::table
        .find(("rx_home", actor))
        .select(live::activity_uri)
        .first::<String>(&mut conn)
        .await
        .optional()
        .unwrap()
        .is_none());
}
