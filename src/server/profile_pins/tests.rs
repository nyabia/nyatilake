use super::*;
use crate::server::{
    schema::{blocks, outbox},
    CONFIG,
};
use clap::Parser;

const OWNER: &str = "profile_pin_owner";
const VIEWER: &str = "profile_pin_viewer";

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn profile_pins_are_owned_bounded_visible_and_separate_from_pagination() {
    CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    diesel::insert_into(accounts::table)
        .values([OWNER, VIEWER].map(|id| {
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
    let ids: Vec<_> = (0..27)
        .map(|index| format!("profile_pin_note_{index:02}"))
        .collect();
    diesel::insert_into(notes::table)
        .values(
            ids.iter()
                .enumerate()
                .map(|(index, id)| {
                    (
                        notes::id.eq(id),
                        notes::author_id.eq(OWNER),
                        notes::audience_id.eq(OWNER),
                        notes::text.eq("Note"),
                        notes::request_id.eq(id),
                        notes::local_author.eq(true),
                        notes::visibility.eq(match index {
                            0 => "followers",
                            1 => "specified",
                            2 => "home",
                            _ => "public",
                        }),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    assert!(set_in(&mut conn, VIEWER, &ids[2], true).await.is_err());
    for id in &ids[..2] {
        assert!(set_in(&mut conn, OWNER, id, true).await.is_err());
    }
    for index in [3, 24, 2, 25, 26, 26] {
        assert!(set_in(&mut conn, OWNER, &ids[index], true).await.unwrap());
    }
    assert!(set_in(&mut conn, OWNER, &ids[4], true).await.is_err());
    assert_eq!(
        outbox::table
            .filter(outbox::object_id.eq(OWNER))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        5
    );

    let (pinned, first) = profile_feed(&mut conn, OWNER, None, None).await.unwrap();
    let expected = [26, 25, 2, 24, 3].map(|index| ids[index].as_str());
    assert_eq!(
        pinned.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(first.items.len(), 20);
    assert!(first
        .items
        .iter()
        .all(|n| !expected.contains(&n.id.as_str())));
    assert!(first.next_cursor.is_none());

    assert!(!set_in(&mut conn, OWNER, &ids[24], false).await.unwrap());
    assert!(!set_in(&mut conn, OWNER, &ids[24], false).await.unwrap());
    let (pinned, first) = profile_feed(&mut conn, OWNER, None, None).await.unwrap();
    let cursor = first
        .next_cursor
        .expect("unpin returns a twenty-first written note");
    let (repeated, second) = profile_feed(&mut conn, OWNER, None, Some(cursor))
        .await
        .unwrap();
    assert!(repeated.is_empty());
    assert_eq!(
        second
            .items
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        [ids[4].as_str()]
    );
    assert!(pinned.iter().all(|pin| !first
        .items
        .iter()
        .chain(&second.items)
        .any(|n| n.id == pin.id)));

    diesel::update(notes::table.find(&ids[25]))
        .set(notes::deleted_at.eq(chrono::Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
    let ids_to_publish = local_object_ids(&mut conn, OWNER).await.unwrap();
    assert_eq!(
        ids_to_publish
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        [ids[26].as_str(), ids[2].as_str(), ids[3].as_str()]
    );

    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(OWNER), blocks::blocked_id.eq(VIEWER)))
        .execute(&mut conn)
        .await
        .unwrap();
    let (blocked, posts) = profile_feed(&mut conn, OWNER, Some(VIEWER), None)
        .await
        .unwrap();
    assert!(blocked.is_empty() && posts.items.is_empty());
}
