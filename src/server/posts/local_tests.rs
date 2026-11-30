use super::*;
use crate::server::schema::{accounts, blocks, follows, misskey_note_recipients, mutes, reactions};

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn pure_renotes_hydrate_original_and_preserve_activity_ids() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(
            [
                ("boost_reader", "Reader"),
                ("boost_author", "Author"),
                ("boost_sharer", "Sharer"),
            ]
            .iter()
            .map(|(id, name)| {
                (
                    accounts::id.eq(*id),
                    accounts::username.eq(*id),
                    accounts::display_name.eq(*name),
                    accounts::password_hash.eq("!"),
                )
            })
            .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values([
            (
                notes::id.eq("boost_parent"),
                notes::author_id.eq("boost_author"),
                notes::audience_id.eq("boost_author"),
                notes::text.eq("Parent"),
                notes::visibility.eq("public"),
                notes::request_id.eq("p"),
                notes::reply_to.eq(Option::<String>::None),
                notes::renote_of.eq(Option::<String>::None),
                notes::pure_renote.eq(false),
            ),
            (
                notes::id.eq("boost_original"),
                notes::author_id.eq("boost_author"),
                notes::audience_id.eq("boost_author"),
                notes::text.eq("Original"),
                notes::visibility.eq("public"),
                notes::request_id.eq("o"),
                notes::reply_to.eq(Some("boost_parent".to_owned())),
                notes::renote_of.eq(Some("boost_parent".to_owned())),
                notes::pure_renote.eq(false),
            ),
            (
                notes::id.eq("boost_activity"),
                notes::author_id.eq("boost_sharer"),
                notes::audience_id.eq("boost_sharer"),
                notes::text.eq(""),
                notes::visibility.eq("public"),
                notes::request_id.eq("a"),
                notes::reply_to.eq(Option::<String>::None),
                notes::renote_of.eq(Some("boost_original".to_owned())),
                notes::pure_renote.eq(true),
            ),
            (
                notes::id.eq("boost_reply"),
                notes::author_id.eq("boost_reader"),
                notes::audience_id.eq("boost_reader"),
                notes::text.eq("Reply"),
                notes::visibility.eq("public"),
                notes::request_id.eq("r"),
                notes::reply_to.eq(Some("boost_original".to_owned())),
                notes::renote_of.eq(Option::<String>::None),
                notes::pure_renote.eq(false),
            ),
            (
                notes::id.eq("boost_child"),
                notes::author_id.eq("boost_reader"),
                notes::audience_id.eq("boost_reader"),
                notes::text.eq("Older reply"),
                notes::visibility.eq("public"),
                notes::request_id.eq("c"),
                notes::reply_to.eq(Some("boost_original".to_owned())),
                notes::renote_of.eq(Option::<String>::None),
                notes::pure_renote.eq(false),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(reactions::table)
        .values((
            reactions::note_id.eq("boost_original"),
            reactions::account_id.eq("boost_reader"),
            reactions::emoji.eq("👍"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values(
            (1..=20)
                .map(|n| {
                    (
                        notes::id.eq(format!("boost_extra_{n:02}")),
                        notes::author_id.eq("boost_author"),
                        notes::audience_id.eq("boost_author"),
                        notes::text.eq(""),
                        notes::visibility.eq("public"),
                        notes::request_id.eq(format!("extra_{n}")),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    let viewer = Some("boost_reader");
    let listed = page(
        &mut conn,
        visible_notes(viewer).filter(notes::id.like("boost_%")),
        None,
        viewer,
    )
    .await
    .unwrap();
    assert_eq!(listed.items.len(), PAGE_SIZE as usize);
    assert_eq!(listed.next_cursor.as_deref(), Some("boost_extra_04"));
    assert!(listed.items.iter().any(|note| note.id == "boost_original"));
    assert!(listed.items.iter().all(|note| note.renote_target.is_none()));

    let only_activities = || visible_notes(viewer).filter(notes::id.eq("boost_activity"));
    let activity_page = page(&mut conn, only_activities(), None, viewer)
        .await
        .unwrap();
    assert_eq!(activity_page.items.len(), 1);
    let activity = &activity_page.items[0];
    assert_eq!(activity.id, "boost_activity");
    let original = activity.renote_target.as_deref().unwrap();
    assert_eq!(original.id, "boost_original");
    assert_eq!(original.text, "Original");
    assert_eq!(original.reply_count, 2);
    assert_eq!(original.renote.as_ref().unwrap().id, "boost_parent");
    assert!(original.reactions[0].mine);
    assert!(original.renote_target.is_none());
    assert!(activity.reactions.is_empty());

    let both = page(
        &mut conn,
        visible_notes(viewer).filter(notes::id.eq_any(["boost_activity", "boost_original"])),
        None,
        viewer,
    )
    .await
    .unwrap();
    assert_eq!(both.items.len(), 2);
    assert_eq!(&both.items[0], original);
    assert_eq!(&both.items[1], activity);

    let thread = read_thread(&mut conn, "boost_activity", viewer)
        .await
        .unwrap();
    assert_eq!(thread.note.id, "boost_activity");
    assert_eq!(thread.parent.unwrap().id, "boost_parent");
    assert_eq!(thread.replies.items[0].id, "boost_reply");

    let quote = read_thread(&mut conn, "boost_original", viewer).await.unwrap();
    assert_eq!(quote.note.renote.as_ref().unwrap().id, "boost_parent");
    assert_eq!(quote.note.renote.as_ref().unwrap().excerpt, "Parent");
    diesel::update(notes::table.find("boost_parent")).set(notes::visibility.eq("home"))
        .execute(&mut conn).await.unwrap();
    let quote = read_thread(&mut conn, "boost_original", viewer).await.unwrap();
    assert!(quote.note.renote.is_none());
    diesel::update(notes::table.find("boost_parent")).set(notes::visibility.eq("public"))
        .execute(&mut conn).await.unwrap();

    let older = read_replies(
        &mut conn,
        "boost_activity",
        Some("boost_reply".into()),
        viewer,
    )
    .await
    .unwrap();
    assert_eq!(older.items.len(), 1);
    assert_eq!(older.items[0].id, "boost_child");

    // Each toggle hides the original for the viewer; every restore returns it.
    async fn assert_original_hidden(conn: &mut AsyncPgConnection, viewer: Option<&str>, case: &str) {
        let thread = read_thread(conn, "boost_activity", viewer).await.unwrap();
        assert!(thread.note.renote_target.is_none(), "{case}");
        assert!(thread.note.renote.is_none(), "{case}");
        assert!(thread.parent.is_none(), "{case}");
        assert!(thread.replies.items.is_empty(), "{case}");
    }

    diesel::insert_into(mutes::table)
        .values((mutes::muter_id.eq("boost_reader"), mutes::muted_id.eq("boost_author")))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_original_hidden(&mut conn, viewer, "mute").await;
    diesel::delete(
        mutes::table
            .filter(mutes::muter_id.eq("boost_reader"))
            .filter(mutes::muted_id.eq("boost_author")),
    )
    .execute(&mut conn)
    .await
    .unwrap();

    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq("boost_sharer"), blocks::blocked_id.eq("boost_author")))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_original_hidden(&mut conn, viewer, "block").await;
    diesel::delete(
        blocks::table
            .filter(blocks::blocker_id.eq("boost_sharer"))
            .filter(blocks::blocked_id.eq("boost_author")),
    )
    .execute(&mut conn)
    .await
    .unwrap();

    diesel::update(notes::table.find("boost_original"))
        .set(notes::visibility.eq("followers"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_original_hidden(&mut conn, viewer, "followers").await;
    diesel::update(notes::table.find("boost_original"))
        .set(notes::visibility.eq("public"))
        .execute(&mut conn)
        .await
        .unwrap();

    diesel::update(notes::table.find("boost_original"))
        .set(notes::deleted_at.eq(diesel::dsl::now))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_original_hidden(&mut conn, viewer, "deleted").await;
    diesel::update(notes::table.find("boost_original"))
        .set(notes::deleted_at.eq(Option::<chrono::DateTime<chrono::Utc>>::None))
        .execute(&mut conn)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn renote_local_normalizes_home_targets_and_replays_idempotently() {
    use clap::Parser;
    super::super::CONFIG.get_or_init(|| super::super::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values([
            (
                accounts::id.eq("rn_sharer"),
                accounts::username.eq("rn_sharer"),
                accounts::display_name.eq("Sharer"),
                accounts::password_hash.eq("!"),
            ),
            (
                accounts::id.eq("rn_author"),
                accounts::username.eq("rn_author"),
                accounts::display_name.eq("Author"),
                accounts::password_hash.eq("!"),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values([
            (
                notes::id.eq("rn_home"),
                notes::author_id.eq("rn_author"),
                notes::audience_id.eq("rn_author"),
                notes::text.eq("Home original"),
                notes::visibility.eq("home"),
                notes::request_id.eq("rh"),
            ),
            (
                notes::id.eq("rn_public"),
                notes::author_id.eq("rn_author"),
                notes::audience_id.eq("rn_author"),
                notes::text.eq("Public"),
                notes::visibility.eq("public"),
                notes::request_id.eq("rp"),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();

    async fn stored_visibility(conn: &mut AsyncPgConnection, id: &str) -> String {
        notes::table
            .find(id)
            .select(notes::visibility)
            .first::<String>(conn)
            .await
            .unwrap()
    }

    // A public request on a home original is stored as home, never a wider scope.
    let first = renote_local(
        &mut conn,
        "rn_sharer",
        "rn_home",
        Visibility::Public,
        "renote-local:rn-1",
    )
    .await
    .unwrap();
    assert_eq!(stored_visibility(&mut conn, &first).await, "home");

    let notices_for_author = || visible_notifications("rn_author").select(NoticeRow::as_select());
    let rows = notices_for_author().load(&mut conn).await.unwrap();
    let [notice]: [Notification; 1] = hydrate_notifications(&mut conn, rows, "rn_author")
        .await
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(notice.kind, "renote");
    assert_eq!(notice.actor.id, "rn_sharer");
    assert_eq!(notice.note_id.as_deref(), Some("rn_home"));
    assert_eq!(notice.text, "Home original");
    assert!(!notice.read);
    diesel::update(notices::table.find(&notice.id))
        .set(notices::read_at.eq(Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();

    // The same request id replays to the same renote no matter which eligible
    // scope the client repeats.
    let replay = renote_local(
        &mut conn,
        "rn_sharer",
        "rn_home",
        Visibility::Home,
        "renote-local:rn-1",
    )
    .await
    .unwrap();
    assert_eq!(replay, first);
    let after_replay = notices_for_author().load::<NoticeRow>(&mut conn).await.unwrap();
    assert_eq!(after_replay.len(), 1);
    assert_eq!(after_replay[0].id, notice.id);
    assert!(after_replay[0].read_at.is_some());
    let events = || outbox::table
        .filter(outbox::object_id.eq(&notice.id))
        .filter(outbox::event_type.eq("notification.changed"))
        .count();
    assert_eq!(events().get_result::<i64>(&mut conn).await.unwrap(), 1);

    diesel::insert_into(renote_mutes::table)
        .values((
            renote_mutes::muter_id.eq("rn_author"),
            renote_mutes::muted_id.eq("rn_sharer"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(notices_for_author().load::<NoticeRow>(&mut conn).await.unwrap().is_empty());

    // The original reports the share as the viewer's own renote for cancellation.
    let own = page(
        &mut conn,
        visible_notes(Some("rn_sharer")).filter(notes::id.eq("rn_home")),
        None,
        Some("rn_sharer"),
    )
    .await
    .unwrap();
    assert_eq!(own.items[0].my_renote_id.as_deref(), Some(first.as_str()));

    // A home request on a public original keeps home; the request id stays
    // bound to its original target.
    let home_on_public = renote_local(
        &mut conn,
        "rn_sharer",
        "rn_public",
        Visibility::Home,
        "renote-local:rn-2",
    )
    .await
    .unwrap();
    assert_eq!(
        stored_visibility(&mut conn, &home_on_public).await,
        "home"
    );
    let conflict = renote_local(
        &mut conn,
        "rn_sharer",
        "rn_home",
        Visibility::Home,
        "renote-local:rn-2",
    )
    .await
    .unwrap_err();
    assert!(conflict.0.to_string().contains("이미 사용"), "{conflict:?}");

    diesel::delete(renote_mutes::table.find(("rn_author", "rn_sharer")))
        .execute(&mut conn)
        .await
        .unwrap();
    let after_unmute = notices_for_author().load::<NoticeRow>(&mut conn).await.unwrap();
    assert_eq!(after_unmute.len(), 1, "renotes made while muted do not notify");
    assert_eq!(after_unmute[0].id, notice.id);

    renote_local(&mut conn, "rn_author", "rn_public", Visibility::Public, "renote-local:self")
        .await
        .unwrap();
    assert_eq!(notices_for_author().load::<NoticeRow>(&mut conn).await.unwrap().len(), 1);

    diesel::update(notes::table.find(&first))
        .set(notes::deleted_at.eq(Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
    retract_share_notice(&mut conn, &first, "rn_sharer", true, "rn_home")
        .await
        .unwrap();
    assert!(notices_for_author().load::<NoticeRow>(&mut conn).await.unwrap().is_empty());
    assert_eq!(events().get_result::<i64>(&mut conn).await.unwrap(), 2);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn social_timeline_merges_home_and_local_with_one_cursor() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values([
            ("reader", "Reader", None),
            ("nearby", "Nearby", None),
            ("remote", "Remote", Some("peer.example")),
            ("stranger", "Stranger", Some("peer.example")),
            ("muted", "Muted", None),
            ("blocked", "Blocked", None),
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
    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq("reader"),
            follows::followee_id.eq("remote"),
            follows::with_replies.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(mutes::table)
        .values((mutes::muter_id.eq("reader"), mutes::muted_id.eq("muted")))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq("blocked"), blocks::blocked_id.eq("reader")))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values(
            (1..=30)
                .map(|n| {
                    let author = match n {
                        21 => "stranger",
                        n if n % 3 == 0 => "remote",
                        n if n % 3 == 1 => "nearby",
                        _ => "reader",
                    };
                    (
                        notes::id.eq(format!("social_{n:02}")),
                        notes::author_id.eq(author),
                        notes::audience_id.eq(author),
                        notes::text.eq(""),
                        notes::visibility.eq(match n {
                            30 => "followers",
                            21 => "specified",
                            _ => "public",
                        }),
                        notes::request_id.eq(format!("social_{n:02}")),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(misskey_note_recipients::table)
        .values((
            misskey_note_recipients::account_id.eq("reader"),
            misskey_note_recipients::note_id.eq("social_21"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values([
            ("social_31", "remote", "public"),
            ("social_32", "stranger", "public"),
            ("social_33", "muted", "public"),
            ("social_34", "blocked", "public"),
            ("social_35", "nearby", "specified"),
        ]
        .iter()
        .map(|(id, author, visibility)| {
            (
                notes::id.eq(*id),
                notes::author_id.eq(*author),
                notes::audience_id.eq(*author),
                notes::text.eq(""),
                notes::visibility.eq(*visibility),
                notes::request_id.eq(id.trim_start_matches("social_")),
            )
        })
        .collect::<Vec<_>>())
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(
        notes::table.filter(notes::id.eq_any(["social_31", "social_28"])),
    )
    .set(notes::reply_to.eq("social_32"))
    .execute(&mut conn)
    .await
    .unwrap();

    let first = social_rows(&mut conn, "reader", None, Some("social_99"))
        .await
        .unwrap();
    assert_eq!(first.len(), PAGE_SIZE as usize + 1);
    let before = &first[PAGE_SIZE as usize - 1].id;
    let ceiling = &first[0].id;
    assert_eq!(ceiling, "social_30");

    let more = social_rows(&mut conn, "reader", Some(before), Some(ceiling))
        .await
        .unwrap();
    let ids: Vec<_> = first
        .iter()
        .take(PAGE_SIZE as usize)
        .chain(&more)
        .filter(|row| row.id.starts_with("social_"))
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(
        ids,
        (1..=30)
            .rev()
            .map(|n| format!("social_{n:02}"))
            .collect::<Vec<_>>()
    );

    let clipped = social_rows(&mut conn, "reader", None, Some("social_10"))
        .await
        .unwrap();
    assert_eq!(
        clipped
            .iter()
            .filter(|row| row.id.starts_with("social_"))
            .count(),
        10
    );
    assert_eq!(clipped[0].id, "social_10");
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn local_timeline_tracks_author_origin() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values([
            (
                accounts::id.eq("origin_local"),
                accounts::username.eq("origin_local"),
                accounts::display_name.eq("Local"),
                accounts::password_hash.eq("!"),
                accounts::host.eq(Option::<String>::None),
            ),
            (
                accounts::id.eq("origin_peer"),
                accounts::username.eq("origin_peer"),
                accounts::display_name.eq("Peer"),
                accounts::password_hash.eq("!"),
                accounts::host.eq(Some("peer.example".to_owned())),
            ),
        ])
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values([
            ("origin_a", "origin_local", "public", "a"),
            ("origin_b", "origin_peer", "public", "b"),
            ("origin_c", "origin_peer", "followers", "c"),
            ("origin_d", "origin_peer", "public", "d"),
        ]
        .iter()
        .map(|(id, author, visibility, request)| {
            (
                notes::id.eq(*id),
                notes::author_id.eq(*author),
                notes::audience_id.eq(*author),
                notes::text.eq(""),
                notes::visibility.eq(*visibility),
                notes::request_id.eq(*request),
            )
        })
        .collect::<Vec<_>>())
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(notes::table.find("origin_d"))
        .set(notes::deleted_at.eq(diesel::dsl::now))
        .execute(&mut conn)
        .await
        .unwrap();

    let local_ids = || {
        notes::table
            .filter(notes::local_author)
            .filter(notes::visibility.eq("public"))
            .filter(notes::deleted_at.is_null())
            .filter(notes::author_id.eq_any(["origin_local", "origin_peer"]))
            .select(notes::id)
            .order(notes::id.asc())
    };
    assert_eq!(
        local_ids().load::<String>(&mut conn).await.unwrap(),
        ["origin_a"]
    );

    diesel::update(accounts::table.find("origin_local"))
        .set(accounts::host.eq(Some("elsewhere.example".to_owned())))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(accounts::table.find("origin_peer"))
        .set(accounts::host.eq(Option::<String>::None))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        local_ids().load::<String>(&mut conn).await.unwrap(),
        ["origin_b"]
    );
    diesel::update(notes::table.find("origin_a"))
        .set(notes::author_id.eq("origin_peer"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        local_ids().load::<String>(&mut conn).await.unwrap(),
        ["origin_a", "origin_b"]
    );
    let mismatch = diesel::update(notes::table.find("origin_a"))
        .set(notes::local_author.eq(false))
        .execute(&mut conn)
        .await;
    assert!(matches!(
        mismatch,
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::ForeignKeyViolation,
            _
        ))
    ));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn profile_handles_match_cached_and_imported_accounts() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    diesel::insert_into(accounts::table)
        .values(
            [
                ("profile_local", "local_name", None, false),
                ("profile_imported", "imported", Some("imported.test"), false),
                ("profile_mixed", "Mixed_Case", Some("profile.test"), false),
                ("profile_other", "MixedXCase", Some("profile.test"), false),
                ("profile_exact", "Twin", Some("profile.test"), false),
                ("profile_suspended", "twin", Some("profile.test"), true),
            ]
            .map(|(id, username, host, suspended)| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(username),
                    accounts::host.eq(host),
                    accounts::display_name.eq(username),
                    accounts::password_hash.eq("!"),
                    accounts::is_suspended.eq(suspended),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(site_settings::table)
        .set(site_settings::guest_content.eq("public"))
        .execute(&mut conn)
        .await
        .unwrap();

    let domain = "lake.test:8443";
    for (handle, expected) in [
        ("Local_Name", Some("profile_local")),
        ("@Local_Name@LAKE.TEST:8443", Some("profile_local")),
        ("local_name@lake.test", None),
        ("IMPORTED@IMPORTED.TEST", Some("profile_imported")),
        ("Mixed_Case@profile.test", Some("profile_mixed")),
        ("mixed_case@PROFILE.TEST", Some("profile_mixed")),
        ("mixed_case@missing.test", None),
        ("Twin@profile.test", Some("profile_exact")),
        ("twin@profile.test", None),
        ("TWIN@profile.test", None),
    ] {
        for guest in [false, true] {
            let user = read_profile_user(&mut conn, handle, domain, guest)
                .await
                .unwrap();
            assert_eq!(user.ok().as_ref().map(|user| user.id.as_str()), expected, "{handle}");
        }
    }

    use crate::server::schema::federation_domain_rules as rules;
    diesel::insert_into(rules::table)
        .values((rules::rule.eq("blocked"), rules::host.eq("imported.test")))
        .execute(&mut conn)
        .await
        .unwrap();
    for (handle, expected) in [
        ("twin@profile.test", ProfileMiss::Unavailable),
        ("TWIN@profile.test", ProfileMiss::Unavailable),
        ("imported@imported.test", ProfileMiss::Unavailable),
        ("mixed_case@missing.test", ProfileMiss::Unknown),
    ] {
        assert_eq!(
            read_profile_user(&mut conn, handle, domain, false).await.unwrap().err(),
            Some(expected),
        );
    }
    diesel::delete(rules::table.find(("blocked", "imported.test")))
        .execute(&mut conn)
        .await
        .unwrap();

    diesel::update(site_settings::table)
        .set(site_settings::guest_content.eq("local"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(read_profile_user(&mut conn, "imported@imported.test", domain, true)
        .await
        .unwrap()
        .is_err());
    assert!(read_profile_user(&mut conn, "imported@imported.test", domain, false)
        .await
        .unwrap()
        .is_ok());
}
