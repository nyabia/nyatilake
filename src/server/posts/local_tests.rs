use super::{
    hydration::hydrate,
    publication,
    renotes::renote_local,
    thread::{read_replies, read_thread},
};
use crate::models::{
    compose::CreateNote,
    note::Visibility,
    notifications::{Notification, NotificationBody},
};
use crate::server::{
    accounts::UserRow,
    db,
    feeds::{page, social_rows, PAGE_SIZE},
    note_access::{visible_notes, visible_row},
    notifications::{
        hydrate_notifications, visible_notifications, write::retract_share_notice, NoticeRow,
    },
    profiles::{read_profile_user, ProfileMiss},
    schema::{
        accounts, blocks, follows, misskey_note_recipients, mutes, notes, notifications as notices,
        outbox, reactions, renote_mutes, site_settings,
    },
};
use chrono::Utc;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn pure_renotes_hydrate_original_and_preserve_activity_ids() {
    use crate::server::federation::properties::CAT_IRI;
    use clap::Parser;
    super::super::CONFIG.get_or_init(|| super::super::config::Config::parse_from(["test"]));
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
                    accounts::extension_properties.eq(if *id == "boost_sharer" {
                        serde_json::json!({ (CAT_IRI): true })
                    } else {
                        serde_json::json!({})
                    }),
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
                notes::author_id.eq("boost_sharer"),
                notes::audience_id.eq("boost_sharer"),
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
    assert!(activity.renote.as_ref().unwrap().author_avatar.is_none());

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
    diesel::update(notes::table.find("boost_parent"))
        .set((
            notes::reply_to.eq(Some("boost_extra_01")),
            notes::cw.eq(Some("Parent warning")),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let thread = read_thread(&mut conn, "boost_activity", viewer)
        .await
        .unwrap();
    assert_eq!(thread.note.id, "boost_activity");
    assert_eq!(
        thread
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["boost_extra_01", "boost_parent"]
    );
    assert_eq!(thread.ancestors[1].cw.as_deref(), Some("Parent warning"));

    let parent = thread
        .note
        .renote_target
        .as_ref()
        .unwrap()
        .reply_parent
        .as_ref()
        .unwrap();
    assert_eq!(
        (&*parent.id, &*parent.handle, &*parent.display_name),
        ("boost_parent", "boost_sharer", "Sharer")
    );
    assert_eq!(
        parent.body,
        crate::models::note::ReplyParentBody::Warning("Parent warning".into())
    );
    assert_eq!(thread.replies.items[0].id, "boost_reply");
    assert_eq!(
        thread.replies.items[0].own_publish_receipt.as_deref(),
        Some("r")
    );
    assert!(original.own_publish_receipt.is_none());

    let guest = read_thread(&mut conn, "boost_reply", None).await.unwrap();
    assert_eq!(
        guest
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["boost_extra_01", "boost_parent", "boost_original"]
    );
    assert!(serde_json::to_value(&guest.note)
        .unwrap()
        .get("own_publish_receipt")
        .is_none());
    diesel::update(notes::table.find("boost_parent"))
        .set(notes::visibility.eq("specified"))
        .execute(&mut conn)
        .await
        .unwrap();
    let hidden = read_thread(&mut conn, "boost_reply", viewer).await.unwrap();
    assert_eq!(
        hidden
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["boost_original"]
    );
    let owner = read_thread(&mut conn, "boost_reply", Some("boost_sharer"))
        .await
        .unwrap();
    assert_eq!(owner.ancestors.len(), 3);
    let hidden_guest = read_thread(&mut conn, "boost_reply", None).await.unwrap();
    assert_eq!(
        hidden_guest
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["boost_original"]
    );
    diesel::update(notes::table.find("boost_parent"))
        .set((
            notes::visibility.eq("public"),
            notes::deleted_at.eq(Some(Utc::now())),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let deleted = read_thread(&mut conn, "boost_reply", Some("boost_sharer"))
        .await
        .unwrap();
    assert_eq!(
        deleted
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["boost_original"]
    );
    diesel::update(notes::table.find("boost_parent"))
        .set((
            notes::deleted_at.eq(None::<chrono::DateTime<Utc>>),
            notes::cw.eq(None::<String>),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let quote = read_thread(&mut conn, "boost_original", viewer)
        .await
        .unwrap();
    assert_eq!(quote.note.renote.as_ref().unwrap().id, "boost_parent");
    assert_eq!(quote.note.renote.as_ref().unwrap().excerpt, "Parent");
    let guest_quote = read_thread(&mut conn, "boost_original", None)
        .await
        .unwrap();
    let quoted_avatar = guest_quote.note.renote.unwrap().author_avatar.unwrap();
    assert_eq!(quoted_avatar.initial, 'S');
    assert_eq!(
        quoted_avatar.extension_properties.get(CAT_IRI),
        Some(&serde_json::Value::Bool(true))
    );
    assert!(!guest_quote
        .note
        .author
        .extension_properties
        .contains_key(CAT_IRI));

    diesel::update(notes::table.find("boost_parent"))
        .set(notes::visibility.eq("home"))
        .execute(&mut conn)
        .await
        .unwrap();
    let quote = read_thread(&mut conn, "boost_original", viewer)
        .await
        .unwrap();
    assert_eq!(
        quote.note.renote.as_ref().map(|target| target.id.as_str()),
        Some("boost_parent")
    );
    diesel::update(notes::table.find("boost_parent"))
        .set(notes::visibility.eq("public"))
        .execute(&mut conn)
        .await
        .unwrap();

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
    async fn assert_original_hidden(
        conn: &mut AsyncPgConnection,
        viewer: Option<&str>,
        case: &str,
    ) {
        let thread = read_thread(conn, "boost_activity", viewer).await.unwrap();
        assert!(thread.note.renote_target.is_none(), "{case}");
        assert!(thread.note.renote.is_none(), "{case}");
        assert!(thread.note.reply_parent.is_none(), "{case}");
        assert!(thread.replies.items.is_empty(), "{case}");
    }

    diesel::insert_into(mutes::table)
        .values((
            mutes::muter_id.eq("boost_reader"),
            mutes::muted_id.eq("boost_author"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_original_hidden(&mut conn, viewer, "mute").await;
    let child = read_thread(&mut conn, "boost_reply", viewer)
        .await
        .unwrap()
        .note;
    assert!(child.reply_parent.is_none() && child.reply_to.is_none());
    diesel::delete(
        mutes::table
            .filter(mutes::muter_id.eq("boost_reader"))
            .filter(mutes::muted_id.eq("boost_author")),
    )
    .execute(&mut conn)
    .await
    .unwrap();

    diesel::insert_into(blocks::table)
        .values((
            blocks::blocker_id.eq("boost_sharer"),
            blocks::blocked_id.eq("boost_author"),
        ))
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
        None,
    )
    .await
    .unwrap();
    assert_eq!(stored_visibility(&mut conn, &first).await, "home");

    let notices_for_author = || visible_notifications("rn_author").select(NoticeRow::as_select());
    let rows = notices_for_author().load(&mut conn).await.unwrap();
    let notifications = hydrate_notifications(&mut conn, rows, "rn_author", None)
        .await
        .unwrap();
    let [notice]: [Notification; 1] = notifications.items.try_into().unwrap();
    assert_eq!(notice.kind, "renote");
    assert_eq!(notice.actor.id, "rn_sharer");
    assert_eq!(notice.note_id.as_deref(), Some("rn_home"));
    assert_eq!(
        notifications.notes["rn_home"].body,
        NotificationBody::Mfm {
            text: "Home original".into(),
            emojis: Vec::new(),
        }
    );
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
        None,
    )
    .await
    .unwrap();
    assert_eq!(replay, first);
    let after_replay = notices_for_author()
        .load::<NoticeRow>(&mut conn)
        .await
        .unwrap();
    assert_eq!(after_replay.len(), 1);
    assert_eq!(after_replay[0].id, notice.id);
    assert!(after_replay[0].read_at.is_some());
    let events = || {
        outbox::table
            .filter(outbox::object_id.eq(&notice.id))
            .filter(outbox::event_type.eq("notification.changed"))
            .count()
    };
    assert_eq!(events().get_result::<i64>(&mut conn).await.unwrap(), 1);

    diesel::insert_into(renote_mutes::table)
        .values((
            renote_mutes::muter_id.eq("rn_author"),
            renote_mutes::muted_id.eq("rn_sharer"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(notices_for_author()
        .load::<NoticeRow>(&mut conn)
        .await
        .unwrap()
        .is_empty());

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
        None,
    )
    .await
    .unwrap();
    assert_eq!(stored_visibility(&mut conn, &home_on_public).await, "home");
    let conflict = renote_local(
        &mut conn,
        "rn_sharer",
        "rn_home",
        Visibility::Home,
        "renote-local:rn-2",
        None,
    )
    .await
    .unwrap_err();
    assert!(conflict.0.to_string().contains("이미 사용"), "{conflict:?}");

    diesel::delete(renote_mutes::table.find(("rn_author", "rn_sharer")))
        .execute(&mut conn)
        .await
        .unwrap();
    let after_unmute = notices_for_author()
        .load::<NoticeRow>(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        after_unmute.len(),
        1,
        "renotes made while muted do not notify"
    );
    assert_eq!(after_unmute[0].id, notice.id);

    renote_local(
        &mut conn,
        "rn_author",
        "rn_public",
        Visibility::Public,
        "renote-local:self",
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        notices_for_author()
            .load::<NoticeRow>(&mut conn)
            .await
            .unwrap()
            .len(),
        1
    );

    diesel::update(notes::table.find(&first))
        .set(notes::deleted_at.eq(Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
    retract_share_notice(&mut conn, &first, "rn_sharer", true, "rn_home")
        .await
        .unwrap();
    assert!(notices_for_author()
        .load::<NoticeRow>(&mut conn)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(events().get_result::<i64>(&mut conn).await.unwrap(), 2);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn renote_local_repeat_replaces_atomically_and_keeps_prior_scope() {
    use clap::Parser;
    super::super::CONFIG.get_or_init(|| super::super::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let actor = "repeat_sharer";
    let target = "repeat_original";
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(actor),
            accounts::username.eq(actor),
            accounts::display_name.eq("Sharer"),
            accounts::password_hash.eq("!"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(target),
            notes::author_id.eq(actor),
            notes::audience_id.eq(actor),
            notes::text.eq("Public original"),
            notes::visibility.eq("public"),
            notes::request_id.eq("original"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let first = renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Home,
        "renote-local:first",
        None,
    )
    .await
    .unwrap();
    let duplicate = renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Public,
        "renote-local:normal",
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        duplicate, first,
        "normal create cannot refresh an existing share"
    );
    let key = "renote-local:repeat";
    let next = renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Public,
        key,
        Some(&first),
    )
    .await
    .unwrap();
    let replay = renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Public,
        key,
        Some(&first),
    )
    .await
    .unwrap();
    assert_eq!(replay, next);
    assert_ne!(next, first);
    assert!(renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Public,
        key,
        Some(&next)
    )
    .await
    .is_err());
    assert!(renote_local(
        &mut conn,
        actor,
        target,
        Visibility::Public,
        "renote-local:stale",
        Some(&first)
    )
    .await
    .is_err());

    let active = notes::table
        .filter(notes::author_id.eq(actor))
        .filter(notes::renote_of.eq(target))
        .filter(notes::pure_renote)
        .filter(notes::deleted_at.is_null())
        .select((notes::id, notes::visibility))
        .load::<(String, String)>(&mut conn)
        .await
        .unwrap();
    let events = outbox::table
        .filter(outbox::object_id.eq_any([&first, &next]))
        .order(outbox::id)
        .select((outbox::object_id, outbox::event_type))
        .load::<(String, String)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        events,
        [
            (first.clone(), "note.created".to_owned()),
            (first, "note.deleted".to_owned()),
            (next.clone(), "note.created".to_owned())
        ]
    );
    assert_eq!(active, [(next, "home".to_owned())]);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn social_timeline_merges_home_and_local_with_one_cursor() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(
            [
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
            .collect::<Vec<_>>(),
        )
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
        .values((
            blocks::blocker_id.eq("blocked"),
            blocks::blocked_id.eq("reader"),
        ))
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
        .values(
            [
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
            .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(notes::table.filter(notes::id.eq_any(["social_31", "social_28"])))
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
        .values(
            [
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
            .collect::<Vec<_>>(),
        )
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
            assert_eq!(
                user.ok().as_ref().map(|user| user.id.as_str()),
                expected,
                "{handle}"
            );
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
            read_profile_user(&mut conn, handle, domain, false)
                .await
                .unwrap()
                .err(),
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
    assert!(
        read_profile_user(&mut conn, "imported@imported.test", domain, true)
            .await
            .unwrap()
            .is_err()
    );
    assert!(
        read_profile_user(&mut conn, "imported@imported.test", domain, false)
            .await
            .unwrap()
            .is_ok()
    );
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn reply_scope_is_independent_without_disclosing_private_thread_participants() {
    use crate::models::note::ReplyParentBody;
    use crate::server::schema::{custom_emojis, note_mentions};
    use clap::Parser;

    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));

    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(
            [
                "reply_writer",
                "reply_parent",
                "reply_selected",
                "reply_body",
            ]
            .map(|id| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(if id == "reply_parent" {
                        "원글 :reply_parent_glyph:"
                    } else {
                        id
                    }),
                    accounts::password_hash.eq("!"),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(custom_emojis::table)
        .values((
            custom_emojis::name.eq("reply_parent_glyph"),
            custom_emojis::mime_type.eq("image/png"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("reply_target"),
            notes::author_id.eq("reply_parent"),
            notes::audience_id.eq("reply_parent"),
            notes::text
                .eq("원문 `:reply_parent_glyph:` **:reply_parent_glyph:** :reply_parent_missing:"),
            notes::is_mfm.eq(true),
            notes::visibility.eq("home"),
            notes::request_id.eq("reply_target"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let prepared = |visibility, handles: Vec<String>| publication::Prepared {
        input: CreateNote {
            reply_to: Some("reply_target".into()),
            reply_recipient_handles: Some(handles),
            text: "hello @reply_body".into(),
            visibility,
            request_id: "reply_request".into(),
            ..Default::default()
        },
        mentions: vec!["reply_body".into()],
        execution: None,
    };
    let reply = publication::create_locked(
        &mut conn,
        "reply_writer",
        prepared(Visibility::Public, vec!["reply_selected".into()]),
        None,
    )
    .await
    .unwrap();
    let selected = notes::table
        .find(&reply)
        .select(notes::reply_recipient_ids)
        .get_result::<Option<Vec<String>>>(&mut conn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected, ["reply_selected"]);
    let body_mentions = note_mentions::table
        .filter(note_mentions::note_id.eq(&reply))
        .select(note_mentions::account_id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    assert_eq!(body_mentions, ["reply_body"]);
    let notified = notices::table
        .filter(notices::note_id.eq(&reply))
        .select(notices::account_id)
        .order(notices::account_id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    assert_eq!(notified, ["reply_body", "reply_selected"]);

    let user = accounts::table
        .find("reply_writer")
        .select(UserRow::as_select())
        .first::<UserRow>(&mut conn)
        .await
        .unwrap();
    let current_reply = |visibility, text: &str, request: &str| CreateNote {
        reply_to: Some("reply_target".into()),
        visibility,
        text: text.into(),
        request_id: request.into(),
        ..Default::default()
    };
    let mut auto = current_reply(
        Visibility::Home,
        "답글에 다른 멘션을 남기지 않음",
        "auto_home",
    );
    let mentions = publication::prepare_recipients(&mut auto, &user)
        .await
        .unwrap();
    assert!(mentions.is_empty() && auto.reply_recipient_handles.is_none());
    let auto = publication::create_locked(
        &mut conn,
        &user.id,
        publication::Prepared {
            input: auto,
            mentions,
            execution: None,
        },
        None,
    )
    .await
    .unwrap();
    let notified = notices::table
        .filter(notices::note_id.eq(&auto))
        .select(notices::account_id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    assert_eq!(notified, ["reply_parent"]);

    let mut followers = current_reply(
        Visibility::Followers,
        "팔로워에게만 보낼 답글",
        "auto_followers",
    );
    let mentions = publication::prepare_recipients(&mut followers, &user)
        .await
        .unwrap();
    let followers = publication::create_locked(
        &mut conn,
        &user.id,
        publication::Prepared {
            input: followers,
            mentions,
            execution: None,
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        notices::table
            .filter(notices::note_id.eq(&followers))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );

    diesel::update(notes::table.find("reply_target"))
        .set(notes::visibility.eq("specified"))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(misskey_note_recipients::table)
        .values((
            misskey_note_recipients::note_id.eq("reply_target"),
            misskey_note_recipients::account_id.eq("reply_writer"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let mut public = current_reply(
        Visibility::Public,
        "원글과 별도로 공개할 내 답글",
        "public_answer",
    );
    let mentions = publication::prepare_recipients(&mut public, &user)
        .await
        .unwrap();
    let widened = publication::create_locked(
        &mut conn,
        &user.id,
        publication::Prepared {
            input: public,
            mentions,
            execution: None,
        },
        None,
    )
    .await
    .unwrap();
    let row = visible_row(&mut conn, None, &widened).await.unwrap();
    let child = hydrate(&mut conn, vec![row], None)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        child.reply_to.is_none() && child.reply_to_handle.is_none() && child.reply_parent.is_none()
    );
    assert!(visible_row(&mut conn, None, "reply_target").await.is_err());

    let viewer = Some("reply_writer");
    let row = visible_row(&mut conn, viewer, &widened).await.unwrap();
    let parent = hydrate(&mut conn, vec![row], viewer)
        .await
        .unwrap()
        .pop()
        .unwrap()
        .reply_parent
        .unwrap();
    assert_eq!(
        parent.body,
        ReplyParentBody::Text(
            "원문 :reply_parent_glyph: :reply_parent_glyph: :reply_parent_missing:".into()
        )
    );
    assert_eq!(parent.name_emojis.len(), 1);
    assert_eq!(parent.name_emojis[0].url, "/emoji-icons/reply_parent_glyph");
    assert_eq!(parent.excerpt_emojis.len(), 1);
    assert_eq!(
        parent.excerpt_emojis[0].start,
        "원문 :reply_parent_glyph: ".len()
    );
    assert_eq!(parent.excerpt_emojis[0].name, "reply_parent_glyph");

    diesel::update(notes::table.find("reply_target"))
        .set(notes::cw.eq("경고"))
        .execute(&mut conn)
        .await
        .unwrap();
    let row = visible_row(&mut conn, viewer, &widened).await.unwrap();
    let parent = hydrate(&mut conn, vec![row], viewer)
        .await
        .unwrap()
        .pop()
        .unwrap()
        .reply_parent
        .unwrap();
    assert_eq!(parent.visibility, Visibility::Specified);
    assert_eq!(parent.body, ReplyParentBody::Warning("경고".into()));
    assert!(parent.excerpt_emojis.is_empty());
    assert_eq!(
        notices::table
            .filter(notices::note_id.eq(&widened))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    for invalid in [vec![], vec!["reply_selected".into()]] {
        assert!(publication::create_locked(
            &mut conn,
            "reply_writer",
            prepared(Visibility::Specified, invalid),
            None,
        )
        .await
        .is_err());
    }
    let mut input = prepared(Visibility::Specified, vec!["reply_parent".into()]);
    input.input.request_id = "direct_reply_request".into();
    let direct = publication::create_locked(&mut conn, "reply_writer", input, None)
        .await
        .unwrap();
    let mut recipients = crate::server::direct::participants(&mut conn, &direct)
        .await
        .unwrap();
    recipients.sort_unstable();
    assert_eq!(recipients, ["reply_parent", "reply_writer"]);
    assert!(note_mentions::table
        .filter(note_mentions::note_id.eq(&direct))
        .load::<(String, String)>(&mut conn)
        .await
        .unwrap()
        .is_empty());

    diesel::insert_into(misskey_note_recipients::table)
        .values((
            misskey_note_recipients::note_id.eq("reply_target"),
            misskey_note_recipients::account_id.eq("reply_body"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    for (text, request) in [
        (
            "[@reply_parent](https://peer.example/@reply_parent) `@reply_writer`",
            "auto_empty",
        ),
        ("안녕하세요 @reply_selected", "auto_outside"),
    ] {
        let mut input = current_reply(Visibility::Specified, text, request);
        let mentions = publication::prepare_recipients(&mut input, &user)
            .await
            .unwrap();
        assert!(publication::create_locked(
            &mut conn,
            &user.id,
            publication::Prepared {
                input,
                mentions,
                execution: None
            },
            None,
        )
        .await
        .is_err());
    }
    let mut input = current_reply(
        Visibility::Specified,
        "안녕하세요 @reply_body",
        "auto_specified",
    );
    let mentions = publication::prepare_recipients(&mut input, &user)
        .await
        .unwrap();
    assert_eq!(input.recipient_handles, ["reply_body"]);
    let note = publication::create_locked(
        &mut conn,
        &user.id,
        publication::Prepared {
            input,
            mentions,
            execution: None,
        },
        None,
    )
    .await
    .unwrap();
    let mut recipients = crate::server::direct::participants(&mut conn, &note)
        .await
        .unwrap();
    recipients.sort_unstable();
    assert_eq!(recipients, ["reply_body", "reply_writer"]);
    let notified = notices::table
        .filter(notices::note_id.eq(&note))
        .select(notices::account_id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    assert_eq!(notified, ["reply_body"]);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn self_addressed_direct_notes_keep_delivery_and_reads_private() {
    use crate::server::{
        feeds::{local_notes, page_global},
        schema::federation_deliveries,
    };
    use clap::Parser;
    use diesel_async::SimpleAsyncConnection;
    use dioxus::prelude::ServerFnError;

    const AUTHOR: &str = "self_dm_author";
    const FOLLOWER: &str = "self_dm_follower";
    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from(["test", "--federation-enabled"])
    });
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    #[expect(clippy::disallowed_methods, reason = "one static fixture for the local and remote followers")]
    conn.batch_execute(
        "INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES
            ('self_dm_author','self_dm_author','Author','!',NULL),
            ('self_dm_follower','self_dm_follower','Follower','!',NULL),
            ('self_dm_remote','self_dm_remote','Remote','!','peer.example');
         INSERT INTO follows(follower_id,followee_id)
            VALUES ('self_dm_follower','self_dm_author'), ('self_dm_remote','self_dm_author');
         INSERT INTO federation_actors(account_id,actor_uri,inbox_uri,raw_json) VALUES
            ('self_dm_remote','https://peer.example/u/self_dm_remote','https://peer.example/inbox','{}');",
    )
    .await
    .unwrap();
    let user = accounts::table
        .find(AUTHOR)
        .select(UserRow::as_select())
        .first::<UserRow>(&mut conn)
        .await
        .unwrap();

    let mut ids = Vec::<String>::new();
    for (request, text, reply, explicit) in [
        ("dm-root", "@self_dm_author 개인 메모", false, None),
        ("dm-auto-reply", "@self_dm_author 이어서", true, None),
        (
            "dm-manual-reply",
            "@self_dm_follower @self_dm_remote@peer.example 예시",
            true,
            Some(vec!["@SELF_DM_AUTHOR".into()]),
        ),
        (
            "dm-explicit-root",
            "또 다른 개인 메모",
            false,
            Some(vec![AUTHOR.into()]),
        ),
        ("dm-implicit-root", "멘션 없는 개인 메모", false, None),
    ] {
        let mut input = CreateNote {
            text: text.into(),
            visibility: Visibility::Specified,
            request_id: request.into(),
            reply_to: if reply {
                ids.as_slice().first().cloned()
            } else {
                None
            },
            ..Default::default()
        };
        if reply {
            input.reply_recipient_handles = explicit;
        } else {
            input.recipient_handles = explicit.unwrap_or_default();
        }
        publication::validate_note(&input).unwrap();
        let mentions = publication::prepare_recipients(&mut input, &user)
            .await
            .unwrap();
        let id = publication::create_prepared_locked(
            &mut conn,
            &user.id,
            publication::Prepared {
                input,
                mentions,
                execution: None,
            },
        )
        .await
        .unwrap();
        let owner = read_thread(&mut conn, &id, Some(AUTHOR)).await.unwrap();
        assert_eq!(owner.note.text, text);
        assert_eq!(owner.note.recipient_handles, [AUTHOR]);
        for viewer in [None, Some(FOLLOWER), Some("self_dm_remote")] {
            assert!(matches!(
                read_thread(&mut conn, &id, viewer).await,
                Err(ServerFnError::ServerError { code: 404, .. })
            ));
            assert!(matches!(
                read_replies(&mut conn, &id, None, viewer).await,
                Err(ServerFnError::ServerError { code: 404, .. })
            ));
        }
        ids.push(id);
    }

    let mut invalid = CreateNote {
        text: "수신 범위를 넓히는 답글".into(),
        visibility: Visibility::Specified,
        request_id: "dm-invalid-reply".into(),
        reply_to: ids.as_slice().first().cloned(),
        recipient_handles: vec![AUTHOR.into(), FOLLOWER.into()],
        ..Default::default()
    };
    let mentions = publication::prepare_recipients(&mut invalid, &user)
        .await
        .unwrap();
    let result = publication::create_prepared_locked(
        &mut conn,
        &user.id,
        publication::Prepared {
            input: invalid,
            mentions,
            execution: None,
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(db::TransactionError(ServerFnError::ServerError {
            code: 403,
            ..
        }))
    ));

    for (viewer, expected) in [(AUTHOR, 1), (FOLLOWER, 0)] {
        let rows = social_rows(&mut conn, viewer, None, None).await.unwrap();
        for id in &ids {
            assert_eq!(rows.iter().filter(|row| &row.id == id).count(), expected);
        }
    }
    let local = local_notes(AUTHOR, None)
        .filter(notes::id.eq_any(&ids))
        .count()
        .get_result::<i64>(&mut conn)
        .await
        .unwrap();
    assert_eq!(local, 0);
    let global = page_global(&mut conn, AUTHOR, None, None).await.unwrap();
    assert!(!global.items.iter().any(|note| ids.contains(&note.id)));

    let notifications = notices::table
        .filter(notices::note_id.eq_any(&ids))
        .count()
        .get_result::<i64>(&mut conn)
        .await
        .unwrap();
    assert_eq!(notifications, 0);
    let deliveries = federation_deliveries::table
        .filter(federation_deliveries::actor_id.eq(AUTHOR))
        .count()
        .get_result::<i64>(&mut conn)
        .await
        .unwrap();
    assert_eq!(deliveries, 0);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn thread_ancestor_page_stops_at_visibility_deletion_mute_and_cycles() {
    use clap::Parser;
    super::super::CONFIG.get_or_init(|| super::super::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(["deep_viewer", "deep_author", "deep_muted"].map(|id| {
            (
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
            )
        }))
        .execute(&mut conn)
        .await
        .unwrap();

    let last = PAGE_SIZE + 5;
    let boundary = last - 10;
    for n in 0..=last {
        let id = format!("deep_{n:02}");
        let author = if n == boundary {
            "deep_muted"
        } else {
            "deep_author"
        };
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(&id),
                notes::author_id.eq(author),
                notes::audience_id.eq(author),
                notes::text.eq(&id),
                notes::visibility.eq("public"),
                notes::request_id.eq(&id),
                notes::reply_to.eq((n > 0).then(|| format!("deep_{:02}", n - 1))),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let focus = format!("deep_{last:02}");
    let viewer = Some("deep_viewer");
    let thread = read_thread(&mut conn, &focus, viewer).await.unwrap();
    assert_eq!(
        thread
            .ancestors
            .iter()
            .map(|note| note.id.clone())
            .collect::<Vec<_>>(),
        (last - PAGE_SIZE..last)
            .map(|n| format!("deep_{n:02}"))
            .collect::<Vec<_>>()
    );
    let older = read_thread(&mut conn, &thread.ancestors[0].public_id, viewer)
        .await
        .unwrap();
    assert_eq!(older.ancestors.len(), (last - PAGE_SIZE) as usize);

    let boundary_id = format!("deep_{boundary:02}");
    diesel::update(notes::table.find(&boundary_id))
        .set(notes::visibility.eq("specified"))
        .execute(&mut conn)
        .await
        .unwrap();
    let hidden = read_thread(&mut conn, &focus, viewer).await.unwrap();
    assert_eq!(hidden.ancestors.len(), 9);
    assert!(hidden.ancestors.iter().all(|note| note.id != boundary_id));
    assert_eq!(
        read_thread(&mut conn, &focus, None)
            .await
            .unwrap()
            .ancestors
            .len(),
        9
    );
    assert_eq!(
        read_thread(&mut conn, &focus, Some("deep_muted"))
            .await
            .unwrap()
            .ancestors
            .len(),
        PAGE_SIZE as usize
    );

    diesel::update(notes::table.find(&boundary_id))
        .set((
            notes::visibility.eq("public"),
            notes::deleted_at.eq(Some(Utc::now())),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        read_thread(&mut conn, &focus, viewer)
            .await
            .unwrap()
            .ancestors
            .len(),
        9
    );
    diesel::update(notes::table.find(&boundary_id))
        .set(notes::deleted_at.eq(None::<chrono::DateTime<Utc>>))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(mutes::table)
        .values((
            mutes::muter_id.eq("deep_viewer"),
            mutes::muted_id.eq("deep_muted"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        read_thread(&mut conn, &focus, viewer)
            .await
            .unwrap()
            .ancestors
            .len(),
        9
    );
    assert_eq!(
        read_thread(&mut conn, &boundary_id, viewer)
            .await
            .unwrap()
            .note
            .id,
        boundary_id
    );
    diesel::delete(
        mutes::table
            .filter(mutes::muter_id.eq("deep_viewer"))
            .filter(mutes::muted_id.eq("deep_muted")),
    )
    .execute(&mut conn)
    .await
    .unwrap();

    diesel::update(notes::table.find("deep_05"))
        .set(notes::reply_to.eq(Some("deep_08")))
        .execute(&mut conn)
        .await
        .unwrap();
    let cycle = read_thread(&mut conn, "deep_08", viewer).await.unwrap();
    assert_eq!(
        cycle
            .ancestors
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["deep_05", "deep_06", "deep_07"]
    );
}
