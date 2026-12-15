use super::*;
use crate::server::schema::{blocks, federation_follows, misskey_note_recipients, site_settings};
use diesel_async::AsyncConnection;

const OWNER: &str = "profile_stats_owner";
const READER: &str = "profile_stats_reader";
const OTHER: &str = "profile_stats_other";

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn profile_stats_count_only_visible_posts_and_confirmed_follows() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    diesel::update(site_settings::table.filter(site_settings::id))
        .set(site_settings::guest_content.eq("public"))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(accounts::table)
        .values([OWNER, READER, OTHER].map(|id| {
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
    diesel::insert_into(notes::table)
        .values(
            [
                ("stats_public", OWNER, "public", false),
                ("stats_home", OWNER, "home", false),
                ("stats_followers", OWNER, "followers", false),
                ("stats_to_reader", OWNER, "specified", false),
                ("stats_to_other", OWNER, "specified", false),
                ("stats_deleted", OWNER, "public", true),
                ("stats_unrelated", OTHER, "public", false),
            ]
            .map(|(id, author, visibility, deleted)| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq(author),
                    notes::audience_id.eq(author),
                    notes::text.eq("Note"),
                    notes::request_id.eq(id),
                    notes::local_author.eq(true),
                    notes::visibility.eq(visibility),
                    notes::deleted_at.eq(deleted.then(chrono::Utc::now)),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(misskey_note_recipients::table)
        .values(
            [(READER, "stats_to_reader"), (OTHER, "stats_to_other")].map(|(account, note)| {
                (
                    misskey_note_recipients::account_id.eq(account),
                    misskey_note_recipients::note_id.eq(note),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq(OWNER),
            follows::followee_id.eq(OTHER),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_follows::table)
        .values(
            [(OWNER, READER), (READER, OWNER)].map(|(follower, followee)| {
                (
                    federation_follows::follower_id.eq(follower),
                    federation_follows::followee_id.eq(followee),
                    federation_follows::state.eq("pending"),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();

    let guest = read_stats(&mut conn, OWNER, None).await.unwrap();
    assert_eq!(
        guest,
        ProfileStats {
            posts: 2,
            following: 1,
            followers: Some(0)
        }
    );
    let pending = read_stats(&mut conn, OWNER, Some(READER)).await.unwrap();
    assert_eq!(pending, ProfileStats { posts: 3, ..guest });
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(OWNER))
            .await
            .unwrap()
            .posts,
        5
    );

    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq(READER),
            follows::followee_id.eq(OWNER),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let accepted = read_stats(&mut conn, OWNER, Some(READER)).await.unwrap();
    assert_eq!(
        accepted,
        ProfileStats {
            posts: 4,
            followers: Some(1),
            ..guest
        }
    );

    diesel::insert_into(account_follow_policies::table)
        .values((
            account_follow_policies::account_id.eq(OWNER),
            account_follow_policies::approval_required.eq(true),
            account_follow_policies::public_followers.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        read_stats(&mut conn, OWNER, None).await.unwrap().followers,
        None
    );
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(READER))
            .await
            .unwrap()
            .followers,
        None
    );
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(OWNER))
            .await
            .unwrap()
            .followers,
        Some(1)
    );

    diesel::delete(follows::table.find((READER, OWNER)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(READER))
            .await
            .unwrap()
            .posts,
        3
    );
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(OWNER))
            .await
            .unwrap()
            .followers,
        Some(0)
    );

    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(OWNER), blocks::blocked_id.eq(READER)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        read_stats(&mut conn, OWNER, Some(READER))
            .await
            .unwrap()
            .posts,
        0
    );
}
