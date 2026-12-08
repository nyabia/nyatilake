use super::*;
use crate::server::{
    db,
    feeds::page_global,
    schema::{blocks, federation_domain_rules, federation_suspensions, site_settings},
};
use clap::Parser;
use diesel_async::AsyncConnection;

const VIEWER: &str = "gt_viewer";

async fn seed_accounts(conn: &mut AsyncPgConnection) {
    diesel::insert_into(accounts::table)
        .values(
            [
                (VIEWER, None, false),
                ("gt_local", None, false),
                ("gt_remote", Some("global-unfollowed.test"), false),
                ("gt_muted", Some("global-unfollowed.test"), false),
                ("gt_blocks_viewer", None, false),
                ("gt_viewer_blocks", None, false),
                ("gt_silenced", Some("sub.global-silenced.test"), false),
                ("gt_blocked_host", Some("global-blocked.test"), false),
                ("gt_suspended_host", Some("global-suspended.test"), false),
                ("gt_suspended_user", None, true),
            ]
            .map(|(id, host, suspended)| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::host.eq(host),
                    accounts::is_suspended.eq(suspended),
                    accounts::password_hash.eq("!"),
                )
            }),
        )
        .execute(conn)
        .await
        .unwrap();

    diesel::insert_into(mutes::table)
        .values((mutes::muter_id.eq(VIEWER), mutes::muted_id.eq("gt_muted")))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(blocks::table)
        .values(
            [(VIEWER, "gt_viewer_blocks"), ("gt_blocks_viewer", VIEWER)]
                .map(|(from, to)| (blocks::blocker_id.eq(from), blocks::blocked_id.eq(to))),
        )
        .execute(conn)
        .await
        .unwrap();
}

async fn seed_policies(conn: &mut AsyncPgConnection) {
    diesel::update(site_settings::table)
        .set(site_settings::federation_mode.eq("all"))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(federation_domain_rules::table)
        .values(
            [
                ("silenced", "global-silenced.test"),
                ("blocked", "global-blocked.test"),
            ]
            .map(|(rule, host)| {
                (
                    federation_domain_rules::rule.eq(rule),
                    federation_domain_rules::host.eq(host),
                )
            }),
        )
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(federation_suspensions::table)
        .values((
            federation_suspensions::host.eq("global-suspended.test"),
            federation_suspensions::reason.eq("manuallySuspended"),
        ))
        .execute(conn)
        .await
        .unwrap();
}

fn id(n: u8) -> String {
    format!("gt_note_{n:02}")
}

async fn seed_notes(conn: &mut AsyncPgConnection) {
    let public = (1..=23).map(|n| {
        let author = if n % 2 == 0 { "gt_remote" } else { "gt_local" };
        (n, author, "public", None, false)
    });
    let other = [
        (24, VIEWER, "home", None, false),
        (25, VIEWER, "followers", None, false),
        (26, VIEWER, "specified", None, false),
        (27, "gt_muted", "public", None, false),
        (28, "gt_blocks_viewer", "public", None, false),
        (29, "gt_viewer_blocks", "public", None, false),
        (30, "gt_local", "public", None, false),
        (31, "gt_remote", "public", None, false),
        (32, "gt_blocked_host", "public", None, false),
        (33, "gt_suspended_user", "public", None, false),
        (34, "gt_suspended_host", "public", None, false),
        (35, "gt_local", "public", Some(24), true),
        (36, "gt_local", "public", Some(40), true),
        (37, "gt_local", "public", Some(27), true),
        (38, "gt_local", "public", Some(31), true),
        (40, "gt_silenced", "public", None, false),
    ];
    diesel::insert_into(notes::table)
        .values(
            public
                .chain(other)
                .map(|(n, author, visibility, target, pure)| {
                    (
                        notes::id.eq(id(n)),
                        notes::request_id.eq(id(n)),
                        notes::text.eq(id(n)),
                        notes::author_id.eq(author),
                        notes::audience_id.eq(author),
                        notes::visibility.eq(visibility),
                        notes::renote_of.eq(target.map(id)),
                        notes::pure_renote.eq(pure),
                        notes::reference_only.eq(n == 31),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(conn)
        .await
        .unwrap();

    diesel::update(notes::table.find(id(30)))
        .set(notes::deleted_at.eq(diesel::dsl::now))
        .execute(conn)
        .await
        .unwrap();
    diesel::update(notes::table.find(id(22)))
        .set((notes::reply_to.eq(id(24)), notes::renote_of.eq(id(40))))
        .execute(conn)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn global_timeline_filters_discovery_and_paginates() {
    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    seed_accounts(&mut conn).await;
    seed_policies(&mut conn).await;
    seed_notes(&mut conn).await;

    let head = page_global(&mut conn, VIEWER, None, Some(&id(99)))
        .await
        .unwrap();
    assert_eq!(head.items[0].id, id(38));
    assert_eq!(head.items[0].renote_target.as_ref().unwrap().id, id(31));
    assert!(head
        .items
        .iter()
        .any(|note| note.author.id == "gt_remote" && !note.author.following));
    let quote = head.items.iter().find(|note| note.id == id(22)).unwrap();
    assert!(quote.has_renote && quote.renote.is_none() && quote.reply_to.is_none());
    assert!(quote.reply_parent.is_none());

    assert_eq!(head.next_cursor.as_deref(), Some(id(5).as_str()));
    let tail = page_global(&mut conn, VIEWER, head.next_cursor, Some(&id(38)))
        .await
        .unwrap();
    let seen: Vec<_> = head
        .items
        .into_iter()
        .chain(tail.items)
        .map(|note| note.id)
        .collect();
    assert_eq!(
        seen,
        std::iter::once(38)
            .chain((1..=23).rev())
            .map(id)
            .collect::<Vec<_>>()
    );
    assert!(tail.next_cursor.is_none());

    let frozen = page_global(&mut conn, VIEWER, None, Some(&id(2)))
        .await
        .unwrap();
    assert_eq!(
        frozen
            .items
            .into_iter()
            .map(|note| note.id)
            .collect::<Vec<_>>(),
        [id(2), id(1)]
    );
    assert!(event_candidate(&mut conn, &id(22)).await.unwrap());
    for n in [24, 25, 26, 30, 31, 32, 33, 34, 35, 36, 40] {
        assert!(!event_candidate(&mut conn, &id(n)).await.unwrap(), "{n}");
    }

    diesel::update(site_settings::table)
        .set(site_settings::federation_mode.eq("none"))
        .execute(&mut conn)
        .await
        .unwrap();
    let local = page_global(&mut conn, VIEWER, None, Some(&id(99)))
        .await
        .unwrap();
    assert_eq!(
        local
            .items
            .into_iter()
            .map(|note| note.id)
            .collect::<Vec<_>>(),
        (1..=23).step_by(2).rev().map(id).collect::<Vec<_>>()
    );
}
