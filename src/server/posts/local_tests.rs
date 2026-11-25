use super::*;
use diesel_async::SimpleAsyncConnection;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn pure_renotes_hydrate_original_and_preserve_activity_ids() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    conn.batch_execute(
        "INSERT INTO accounts(id,username,display_name,password_hash) VALUES
            ('boost_reader','boost_reader','Reader','!'), ('boost_author','boost_author','Author','!'),
            ('boost_sharer','boost_sharer','Sharer','!');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,reply_to,renote_of,pure_renote) VALUES
            ('boost_parent','boost_author','boost_author','Parent','public','p',NULL,NULL,false),
            ('boost_original','boost_author','boost_author','Original','public','o','boost_parent','boost_parent',false),
            ('boost_activity','boost_sharer','boost_sharer','','public','a',NULL,'boost_original',true),
            ('boost_reply','boost_reader','boost_reader','Reply','public','r','boost_original',NULL,false),
            ('boost_child','boost_reader','boost_reader','Older reply','public','c','boost_original',NULL,false);
         INSERT INTO reactions(note_id,account_id,emoji) VALUES ('boost_original','boost_reader','👍');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id)
         SELECT 'boost_extra_' || lpad(n::text, 2, '0'),'boost_author','boost_author','','public','extra_' || n
         FROM generate_series(1,20) n;",
    )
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

    for (hide, restore) in [
        (
            "INSERT INTO mutes(muter_id,muted_id) VALUES ('boost_reader','boost_author')",
            "DELETE FROM mutes WHERE muter_id='boost_reader'",
        ),
        (
            "INSERT INTO blocks(blocker_id,blocked_id) VALUES ('boost_sharer','boost_author')",
            "DELETE FROM blocks WHERE blocker_id='boost_sharer'",
        ),
        (
            "UPDATE notes SET visibility='followers' WHERE id='boost_original'",
            "UPDATE notes SET visibility='public' WHERE id='boost_original'",
        ),
        (
            "UPDATE notes SET deleted_at=now() WHERE id='boost_original'",
            "UPDATE notes SET deleted_at=NULL WHERE id='boost_original'",
        ),
    ] {
        conn.batch_execute(hide).await.unwrap();
        let thread = read_thread(&mut conn, "boost_activity", viewer)
            .await
            .unwrap();
        assert!(thread.note.renote_target.is_none(), "{hide}");
        assert!(thread.note.renote.is_none(), "{hide}");
        assert!(thread.parent.is_none(), "{hide}");
        assert!(thread.replies.items.is_empty(), "{hide}");
        conn.batch_execute(restore).await.unwrap();
    }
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
    conn.batch_execute(
        "INSERT INTO accounts(id,username,display_name,password_hash) VALUES
            ('rn_sharer','rn_sharer','Sharer','!'), ('rn_author','rn_author','Author','!');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id) VALUES
            ('rn_home','rn_author','rn_author','Home original','home','rh'),
            ('rn_public','rn_author','rn_author','Public','public','rp');",
    )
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
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn social_timeline_merges_home_and_local_with_one_cursor() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    conn.batch_execute(
        "INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES
            ('reader','reader','Reader','!',NULL), ('nearby','nearby','Nearby','!',NULL),
            ('remote','remote','Remote','!','peer.example'), ('stranger','stranger','Stranger','!','peer.example'),
            ('muted','muted','Muted','!',NULL), ('blocked','blocked','Blocked','!',NULL);
         INSERT INTO follows(follower_id,followee_id,with_replies) VALUES ('reader','remote',false);
         INSERT INTO mutes(muter_id,muted_id) VALUES ('reader','muted');
         INSERT INTO blocks(blocker_id,blocked_id) VALUES ('blocked','reader');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id)
         SELECT id,author,author,'',CASE n WHEN 30 THEN 'followers' WHEN 21 THEN 'specified' ELSE 'public' END,id
         FROM generate_series(1,30) n
         CROSS JOIN LATERAL (SELECT 'social_' || lpad(n::text,2,'0') id,
             CASE WHEN n=21 THEN 'stranger' WHEN n % 3=0 THEN 'remote'
                  WHEN n % 3=1 THEN 'nearby' ELSE 'reader' END author) a;
         INSERT INTO misskey_note_recipients(account_id,note_id) VALUES ('reader','social_21');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id) VALUES
            ('social_31','remote','remote','','public','31'),
            ('social_32','stranger','stranger','','public','32'),
            ('social_33','muted','muted','','public','33'),
            ('social_34','blocked','blocked','','public','34'),
            ('social_35','nearby','nearby','','specified','35');
         UPDATE notes SET reply_to='social_32' WHERE id IN ('social_31','social_28');",
    )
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
    conn.batch_execute(
        "INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES
            ('origin_local','origin_local','Local','!',NULL),
            ('origin_peer','origin_peer','Peer','!','peer.example');
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id) VALUES
            ('origin_a','origin_local','origin_local','','public','a'),
            ('origin_b','origin_peer','origin_peer','','public','b'),
            ('origin_c','origin_peer','origin_peer','','followers','c'),
            ('origin_d','origin_peer','origin_peer','','public','d');
         UPDATE notes SET deleted_at=now() WHERE id='origin_d';",
    )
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

    conn.batch_execute(
        "UPDATE accounts SET host='elsewhere.example' WHERE id='origin_local';
         UPDATE accounts SET host=NULL WHERE id='origin_peer';",
    )
    .await
    .unwrap();
    assert_eq!(
        local_ids().load::<String>(&mut conn).await.unwrap(),
        ["origin_b"]
    );
    conn.batch_execute("UPDATE notes SET author_id='origin_peer' WHERE id='origin_a'")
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
