use super::*;
use crate::server::{
    emojis::{admin, storage},
    schema::misskey_media_files as f,
};
use diesel_async::AsyncConnection;

// The importer owns this singleton table; the application consumes its view.
diesel::table! {
    misskey_media_origin (singleton) {
        singleton -> Bool,
        base_url -> Text,
    }
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn alias_boundaries_public_legacy_metadata_and_keyset_pages() {
    use custom_emojis as c;
    use misskey_emoji_assets as e;
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let origin = "https://archive.example";
    let media = "https://archive.example/emoji.png";
    diesel::insert_into(misskey_media_origin::table)
        .values(misskey_media_origin::base_url.eq(origin))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(f::table)
        .values((
            f::old_id.eq("emoji_asset"),
            f::object_key.eq("emoji.png"),
            f::original_url.eq(media),
            f::sensitive.eq(false),
            f::linked.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let assets = [
        ("legacy_split", "  \tlegacy\t  ", &["Red", "Blue", "Meta%_Alias"][..], false, false, &[][..]),
        ("legacy_exact", "  ", &["Red\u{1}Blue"][..], false, false, &[][..]),
        ("legacy_native", "wrong", &["stale legacy"][..], false, false, &[][..]),
        ("legacy_sensitive", "hidden", &["Meta%_Alias"][..], true, false, &[][..]),
        ("legacy_local_only", "hidden", &["Meta%_Alias"][..], false, true, &[][..]),
        ("legacy_roles", "hidden", &["Meta%_Alias"][..], false, false, &["artists"][..]),
    ];
    diesel::insert_into(e::table)
        .values(assets.map(|(name, category, aliases, sensitive, local_only, roles)| (
            e::old_id.eq(name), e::name.eq(name), e::original_url.eq(media), e::file_id.eq("emoji_asset"),
            e::category.eq(category), e::aliases.eq(aliases), e::sensitive.eq(sensitive),
            e::local_only.eq(local_only), e::allowed_roles.eq(roles),
        )))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(c::table)
        .values(assets.map(|(name, ..)| (
            c::name.eq(name), c::mime_type.eq("image/png"), c::archive_override.eq(name == "legacy_native"),
            c::category.eq((name == "legacy_native").then_some("native category")),
            c::aliases.eq(if name == "legacy_native" { &["Red", "Blue", "Original"][..] } else { &[] }),
            c::sensitive.eq(name == "legacy_sensitive"),
        )))
        .execute(&mut conn)
        .await
        .unwrap();
    let page = load_page(&mut conn, "", None).await.unwrap();
    assert_eq!(page.names, ["legacy_exact", "legacy_native", "legacy_split"]);
    assert_eq!(page.categories["legacy_split"], "\tlegacy\t");
    assert_eq!(page.categories["legacy_native"], "native category");
    assert!(!page.categories.contains_key("legacy_exact"));
    for (term, expected) in [
        ("red\u{1}blue", &["legacy_exact"][..]),
        ("meta%_alias", &["legacy_split"][..]),
        ("metaXzalias", &[][..]),
        ("stale legacy", &[][..]),
        ("ORIGINAL", &["legacy_native"][..]),
    ] {
        assert_eq!(load_page(&mut conn, "", Some(term)).await.unwrap().names, expected);
    }
    assert!(!registered(&mut conn, "legacy_sensitive").await.unwrap());
    assert!(registered(&mut conn, "legacy_native").await.unwrap());
    let all = admin::load_page(&mut conn, "", Some("legacy_")).await.unwrap();
    assert_eq!(all.emojis.len(), assets.len());
    assert!(all.emojis.iter().any(|row| row.name == "legacy_sensitive" && row.sensitive));
    assert!(admin::load_page(&mut conn, "", Some("red\u{1}blue")).await.unwrap().emojis.is_empty());

    let flags = admin::MetadataInput {
        license: Some("attribution".to_owned()), aliases: Some(vec!["Retained".to_owned()]),
        sensitive: Some(true), local_only: Some(true), allowed_roles: Some(vec!["artists".to_owned()]),
        ..Default::default()
    };
    storage::upsert(&mut conn, "legacy_split", "image/png", "emojis/first", &flags).await.unwrap();
    diesel::update(e::table.find("legacy_split")).set(e::category.eq("new legacy")).execute(&mut conn).await.unwrap();
    storage::upsert(&mut conn, "legacy_split", "image/webp", "emojis/second", &Default::default()).await.unwrap();
    let replaced = admin::load_page(&mut conn, "", Some("retained")).await.unwrap().emojis.pop().unwrap();
    assert_eq!(replaced.category.as_deref(), Some("\tlegacy\t"));
    assert_eq!(replaced.license.as_deref(), Some("attribution"));
    assert_eq!(replaced.allowed_roles, ["artists"]);
    assert!(replaced.local_only && replaced.sensitive);
    assert!(registered(&mut conn, "legacy_split").await.unwrap());
    assert!(!load_page(&mut conn, "", Some("Meta%_Alias")).await.unwrap().names.contains(&"legacy_split".to_owned()));
    storage::upsert(&mut conn, "legacy_split", "image/webp", "emojis/third", &admin::MetadataInput {
        category: Some("explicit".to_owned()), aliases: Some(vec![]), sensitive: Some(false),
        local_only: Some(false), allowed_roles: Some(vec![]), ..Default::default()
    }).await.unwrap();
    let cleared = admin::load_page(&mut conn, "", Some("explicit")).await.unwrap().emojis.pop().unwrap();
    assert!(cleared.aliases.is_empty() && cleared.allowed_roles.is_empty());
    assert!(!cleared.sensitive && !cleared.local_only);
    assert_eq!(cleared.license.as_deref(), Some("attribution"));

    let names: Vec<_> = (1..=52).map(|i| format!("page_{i:02}")).collect();
    diesel::insert_into(c::table)
        .values(names.iter().map(|name| (c::name.eq(name), c::mime_type.eq("image/png"))).collect::<Vec<_>>())
        .execute(&mut conn)
        .await
        .unwrap();
    let public = load_page(&mut conn, "", Some("page_")).await.unwrap();
    assert_eq!(public.names, names[..32]);
    assert_eq!(public.next_cursor.as_deref(), Some("page_32"));
    let tail = load_page(&mut conn, public.next_cursor.as_deref().unwrap(), Some("page_")).await.unwrap();
    assert_eq!(tail.names, names[32..]);
    assert!(tail.next_cursor.is_none());
    let admin = admin::load_page(&mut conn, "", Some("page_")).await.unwrap();
    assert_eq!(admin.emojis.len(), 50);
    assert_eq!(admin.next_cursor.as_deref(), Some("page_50"));
    let tail = admin::load_page(&mut conn, admin.next_cursor.as_deref().unwrap(), Some("page_")).await.unwrap();
    assert_eq!(tail.emojis.into_iter().map(|row| row.name).collect::<Vec<_>>(), names[50..]);
    assert!(tail.next_cursor.is_none());
}
