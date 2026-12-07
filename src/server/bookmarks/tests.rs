use super::*;
use crate::server::{
    schema::{accounts, bookmark_undo},
    CONFIG,
};
use clap::Parser;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn undo_restores_surviving_private_memberships_without_overwriting_new_intent() {
    CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let owner = "bookmark_test_a";
    let other = "bookmark_test_b";
    let note = "bookmark_test_note";
    diesel::insert_into(accounts::table)
        .values([owner, other].map(|id| {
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
        .values((
            notes::id.eq(note),
            notes::author_id.eq(owner),
            notes::audience_id.eq(owner),
            notes::text.eq("test"),
            notes::request_id.eq(note),
            notes::local_author.eq(true),
            notes::visibility.eq("followers"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    for name in ["A", "B"] {
        mutations::apply(
            &mut conn,
            owner,
            BookmarkEdit::Create {
                name: name.into(),
                note_id: Some(note.into()),
            },
            true,
        )
        .await
        .unwrap();
    }
    let folder_ids = folders::table
        .filter(folders::account_id.eq(owner))
        .order(folders::name)
        .select(folders::id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    let save = |bookmarked| BookmarkEdit::Save {
        note_id: note.into(),
        bookmarked,
    };
    let undo = |token: &String| BookmarkEdit::Undo {
        token: token.clone(),
    };
    let bmark = bookmarks::table
        .find((owner, note))
        .select(bookmarks::saved_id);
    let ids = members::table
        .filter(members::account_id.eq(owner))
        .filter(members::note_id.eq(note))
        .select(members::folder_id);
    let original = bmark.first::<String>(&mut conn).await.unwrap();
    assert!(require_note(&mut conn, other, note).await.is_err());
    let token = mutations::apply(&mut conn, owner, save(false), true)
        .await
        .unwrap()
        .unwrap();
    assert!(ids.load::<String>(&mut conn).await.unwrap().is_empty());
    assert!(mutations::apply(&mut conn, other, undo(&token), true)
        .await
        .is_err());
    assert!(mutations::apply(
        &mut conn,
        other,
        BookmarkEdit::Delete {
            folder_id: folder_ids[0].clone()
        },
        true
    )
    .await
    .is_err());
    mutations::apply(
        &mut conn,
        owner,
        BookmarkEdit::Delete {
            folder_id: folder_ids[0].clone(),
        },
        true,
    )
    .await
    .unwrap();
    mutations::apply(
        &mut conn,
        owner,
        BookmarkEdit::Create {
            name: "A".into(),
            note_id: None,
        },
        true,
    )
    .await
    .unwrap();
    mutations::apply(&mut conn, owner, undo(&token), true)
        .await
        .unwrap();
    assert_eq!(bmark.first::<String>(&mut conn).await.unwrap(), original);
    assert_eq!(
        ids.load::<String>(&mut conn).await.unwrap(),
        folder_ids[1..]
    );
    assert!(mutations::apply(&mut conn, owner, undo(&token), true)
        .await
        .is_err());

    let token = mutations::apply(&mut conn, owner, save(false), true)
        .await
        .unwrap()
        .unwrap();
    mutations::apply(&mut conn, owner, save(true), false)
        .await
        .unwrap();
    assert!(mutations::apply(&mut conn, owner, undo(&token), true)
        .await
        .is_err());
    assert!(ids.load::<String>(&mut conn).await.unwrap().is_empty());
    let token = mutations::apply(&mut conn, owner, save(false), true)
        .await
        .unwrap()
        .unwrap();
    diesel::update(bookmark_undo::table.find(owner))
        .set(bookmark_undo::expires_at.eq(chrono::Utc::now() - chrono::Duration::minutes(1)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(mutations::apply(&mut conn, owner, undo(&token), true)
        .await
        .is_err());
    mutations::apply(&mut conn, owner, save(true), true)
        .await
        .unwrap();
    let token = mutations::apply(&mut conn, owner, save(false), true)
        .await
        .unwrap()
        .unwrap();
    diesel::update(notes::table.find(note))
        .set(notes::deleted_at.eq(chrono::Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(mutations::apply(&mut conn, owner, undo(&token), true)
        .await
        .is_err());
    assert!(bmark
        .first::<String>(&mut conn)
        .await
        .optional()
        .unwrap()
        .is_none());
}
