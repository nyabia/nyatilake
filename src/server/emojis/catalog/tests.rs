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
        (
            "legacy_split",
            "  \tlegacy\t  ",
            &["Red", "Blue", "Meta%_Alias"][..],
            false,
            false,
            &[][..],
        ),
        (
            "legacy_exact",
            "  ",
            &["Red\u{1}Blue"][..],
            false,
            false,
            &[][..],
        ),
        (
            "legacy_native",
            "wrong",
            &["stale legacy"][..],
            false,
            false,
            &[][..],
        ),
        (
            "legacy_sensitive",
            "hidden",
            &["Meta%_Alias"][..],
            true,
            false,
            &[][..],
        ),
        (
            "legacy_local_only",
            "hidden",
            &["Meta%_Alias"][..],
            false,
            true,
            &[][..],
        ),
        (
            "legacy_roles",
            "hidden",
            &["Meta%_Alias"][..],
            false,
            false,
            &["artists"][..],
        ),
    ];
    diesel::insert_into(e::table)
        .values(
            assets.map(|(name, category, aliases, sensitive, local_only, roles)| {
                (
                    e::old_id.eq(name),
                    e::name.eq(name),
                    e::original_url.eq(media),
                    e::file_id.eq("emoji_asset"),
                    e::category.eq(category),
                    e::aliases.eq(aliases),
                    e::sensitive.eq(sensitive),
                    e::local_only.eq(local_only),
                    e::allowed_roles.eq(roles),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(c::table)
        .values(assets.map(|(name, ..)| {
            (
                c::name.eq(name),
                c::mime_type.eq("image/png"),
                c::archive_override.eq(name == "legacy_native"),
                c::category.eq((name == "legacy_native").then_some("native category")),
                c::aliases.eq(if name == "legacy_native" {
                    &["Red", "Blue", "Original"][..]
                } else {
                    &[]
                }),
                c::sensitive.eq(name == "legacy_sensitive"),
            )
        }))
        .execute(&mut conn)
        .await
        .unwrap();
    let page = load_page(&mut conn, "", None).await.unwrap();
    assert_eq!(
        page.names,
        ["legacy_exact", "legacy_native", "legacy_split"]
    );
    assert_eq!(page.categories["legacy_split"], "\tlegacy\t");
    assert_eq!(page.categories["legacy_native"], "native category");
    assert!(!page.categories.contains_key("legacy_exact"));
    let exact = load_group(&mut conn, Some("\tlegacy\t"), "").await.unwrap();
    assert_eq!(exact.names, ["legacy_split"]);
    assert!(load_group(&mut conn, Some("hidden"), "")
        .await
        .unwrap()
        .names
        .is_empty());
    for (term, expected) in [
        ("red\u{1}blue", &["legacy_exact"][..]),
        ("meta%_alias", &["legacy_split"][..]),
        ("metaXzalias", &[][..]),
        ("stale legacy", &[][..]),
        ("ORIGINAL", &["legacy_native"][..]),
    ] {
        assert_eq!(
            load_page(&mut conn, "", Some(term)).await.unwrap().names,
            expected
        );
    }
    assert!(!registered(&mut conn, "legacy_sensitive").await.unwrap());
    assert!(registered(&mut conn, "legacy_native").await.unwrap());
    let all = admin::load_page(&mut conn, "", Some("legacy_"), None, false)
        .await
        .unwrap();
    assert_eq!(all.emojis.len(), assets.len());
    assert!(all
        .emojis
        .iter()
        .any(|row| row.name == "legacy_sensitive" && row.sensitive));
    let legacy_alias = admin::load_page(&mut conn, "", Some("red\u{1}blue"), None, false)
        .await
        .unwrap();
    assert!(legacy_alias
        .emojis
        .iter()
        .map(|row| row.name.as_str())
        .eq(["legacy_exact"]));

    let flags = admin::MetadataInput {
        license: Some("attribution".to_owned()),
        aliases: Some(vec!["Retained".to_owned()]),
        sensitive: Some(true),
        local_only: Some(true),
        allowed_roles: Some(vec!["artists".to_owned()]),
        ..Default::default()
    };
    storage::upsert(
        &mut conn,
        "legacy_split",
        "image/png",
        "emojis/first",
        &flags,
    )
    .await
    .unwrap();
    diesel::update(e::table.find("legacy_split"))
        .set(e::category.eq("new legacy"))
        .execute(&mut conn)
        .await
        .unwrap();
    storage::upsert(
        &mut conn,
        "legacy_split",
        "image/webp",
        "emojis/second",
        &Default::default(),
    )
    .await
    .unwrap();
    let replaced = admin::load_page(&mut conn, "", Some("retained"), None, false)
        .await
        .unwrap()
        .emojis
        .pop()
        .unwrap();
    assert_eq!(replaced.category.as_deref(), Some("\tlegacy\t"));
    assert_eq!(replaced.license.as_deref(), Some("attribution"));
    assert_eq!(replaced.allowed_roles, ["artists"]);
    assert!(replaced.local_only && replaced.sensitive);
    assert!(registered(&mut conn, "legacy_split").await.unwrap());
    assert!(!load_page(&mut conn, "", Some("Meta%_Alias"))
        .await
        .unwrap()
        .names
        .contains(&"legacy_split".to_owned()));
    storage::upsert(
        &mut conn,
        "legacy_split",
        "image/webp",
        "emojis/third",
        &admin::MetadataInput {
            category: Some("explicit".to_owned()),
            aliases: Some(vec![]),
            sensitive: Some(false),
            local_only: Some(false),
            allowed_roles: Some(vec![]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let cleared = admin::load_page(&mut conn, "", Some("explicit"), None, false)
        .await
        .unwrap()
        .emojis
        .pop()
        .unwrap();
    assert!(cleared.aliases.is_empty() && cleared.allowed_roles.is_empty());
    assert!(!cleared.sensitive && !cleared.local_only);
    assert_eq!(cleared.license.as_deref(), Some("attribution"));

    let names: Vec<_> = (1..=52).map(|i| format!("page_{i:02}")).collect();
    let long_category = format!("old {}", "x".repeat(CATEGORY_MAX_CHARS));
    diesel::insert_into(c::table)
        .values(
            names
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    (
                        c::name.eq(name),
                        c::mime_type.eq("image/png"),
                        c::category.eq(match index {
                            0..=38 => Some("bulk picker group"),
                            39..=48 => Some(long_category.as_str()),
                            50.. => Some("on later pages"),
                            _ => None,
                        }),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    let public = load_page(&mut conn, "", Some("page_")).await.unwrap();
    assert_eq!(public.names, names[..32]);
    assert_eq!(public.next_cursor.as_deref(), Some("page_32"));
    let tail = load_page(
        &mut conn,
        public.next_cursor.as_deref().unwrap(),
        Some("page_"),
    )
    .await
    .unwrap();
    assert_eq!(tail.names, names[32..]);
    assert!(tail.next_cursor.is_none());
    let admin = admin::load_page(&mut conn, "", Some("page_"), None, false)
        .await
        .unwrap();
    assert_eq!(admin.emojis.len(), 50);
    assert_eq!(admin.next_cursor.as_deref(), Some("page_50"));
    let tail = admin::load_page(
        &mut conn,
        admin.next_cursor.as_deref().unwrap(),
        Some("page_"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        tail.emojis
            .into_iter()
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        names[50..]
    );
    assert!(tail.next_cursor.is_none());
    let counts = admin::load_category_counts(&mut conn).await.unwrap();
    assert!(counts
        .iter()
        .any(|group| group.category.as_deref() == Some("on later pages") && group.count == 2));
    let filtered = admin::load_page(&mut conn, "", None, Some("on later pages"), false)
        .await
        .unwrap();
    assert_eq!(
        filtered
            .emojis
            .into_iter()
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        names[50..]
    );

    let groups = load_groups(&mut conn).await.unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|group| (group.category.as_deref(), group.first_name.as_str()))
            .collect::<Vec<_>>(),
        [
            (Some("bulk picker group"), "page_01"),
            (Some("explicit"), "legacy_split"),
            (Some("native category"), "legacy_native"),
            (Some(long_category.as_str()), "page_40"),
            (Some("on later pages"), "page_51"),
            (None, "legacy_exact"),
        ],
    );
    let first = load_group(&mut conn, Some("bulk picker group"), "")
        .await
        .unwrap();
    assert_eq!(first.names, names[..32]);
    assert_eq!(first.next_cursor.as_deref(), Some("page_32"));
    let cursor = first.next_cursor.as_deref().unwrap();
    let rest = load_group(&mut conn, Some("bulk picker group"), cursor)
        .await
        .unwrap();
    assert_eq!(rest.names, names[32..39]);
    assert_eq!(rest.next_cursor, None);

    let old_group = load_group(&mut conn, Some(&long_category), "")
        .await
        .unwrap();
    assert_eq!(old_group.names, names[39..49]);
    let missing = format!("{long_category} missing");
    let error = load_group(&mut conn, Some(&missing), "").await.unwrap_err();
    assert!(matches!(
        error,
        ServerFnError::ServerError { code: 400, .. }
    ));
    let ungrouped = load_group(&mut conn, None, "").await.unwrap();
    assert_eq!(ungrouped.names, ["legacy_exact", "page_50"]);
    assert!(ungrouped.categories.is_empty());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn batch_categories_are_atomic_and_preserve_native_and_archive_metadata() {
    use custom_emojis as c;
    use misskey_emoji_assets as e;

    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    let origin = "https://archive.example";
    let media = "https://archive.example/batch.png";
    diesel::insert_into(misskey_media_origin::table)
        .values(misskey_media_origin::base_url.eq(origin))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(f::table)
        .values((
            f::old_id.eq("batch_file"),
            f::object_key.eq("batch.png"),
            f::original_url.eq(media),
            f::sensitive.eq(false),
            f::linked.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(e::table)
        .values(
            [
                ("batch_restored", "batch_restored", None, "old archive"),
                (
                    "batch_archive_only",
                    "batch_archive_only",
                    None,
                    "old archive",
                ),
                (
                    "batch_remote",
                    "batch_restored",
                    Some("peer.example"),
                    "remote group",
                ),
            ]
            .map(|(id, name, host, category)| {
                (
                    e::old_id.eq(id),
                    e::name.eq(name),
                    e::host.eq(host),
                    e::original_url.eq(media),
                    e::file_id.eq("batch_file"),
                    e::category.eq(category),
                    e::aliases.eq(&["archive alias"][..]),
                    e::license.eq("archive attribution"),
                    e::sensitive.eq(false),
                    e::local_only.eq(false),
                    e::allowed_roles.eq(Vec::<String>::new()),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(c::table)
        .values((
            c::name.eq("batch_restored"),
            c::mime_type.eq("image/png"),
            c::license.eq("native attribution"),
            c::aliases.eq(&["stored alias"][..]),
            c::sensitive.eq(true),
            c::local_only.eq(true),
            c::allowed_roles.eq(&["artists"][..]),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let old = admin::load_page(&mut conn, "", Some("batch_"), Some("old archive"), false)
        .await
        .unwrap();
    assert_eq!(old.emojis.len(), 2);
    assert!(!old.emojis[0].has_preview && old.emojis[1].has_preview);
    assert_eq!(
        load_page(&mut conn, "", Some("batch_"))
            .await
            .unwrap()
            .categories["batch_restored"],
        "old archive"
    );
    let local = ["batch_archive_only".to_owned(), "batch_restored".to_owned()];
    let mut stale = local.to_vec();
    stale.push("batch_missing".to_owned());
    let err = admin::apply_categories(&mut conn, stale, Some("new group"))
        .await
        .unwrap_err();
    assert!(matches!(err, ServerFnError::ServerError { code: 409, .. }));
    assert_eq!(
        admin::load_page(&mut conn, "", Some("batch_"), Some("old archive"), false)
            .await
            .unwrap(),
        old,
    );

    assert_eq!(
        admin::apply_categories(&mut conn, local.to_vec(), Some("new group"))
            .await
            .unwrap(),
        2
    );
    let moved = admin::load_page(&mut conn, "", Some("batch_"), Some("new group"), false)
        .await
        .unwrap();
    assert_eq!(moved.emojis.len(), 2);
    for (after, mut before) in moved.emojis.into_iter().zip(old.emojis) {
        before.category = Some("new group".to_owned());
        assert_eq!(after, before);
    }
    assert_eq!(
        admin::apply_categories(&mut conn, local.to_vec(), None)
            .await
            .unwrap(),
        2
    );
    let ungrouped = admin::load_page(&mut conn, "", Some("batch_"), None, true)
        .await
        .unwrap();
    assert!(ungrouped
        .emojis
        .iter()
        .map(|row| &row.name)
        .eq(local.iter()));
    let picker = load_page(&mut conn, "", Some("batch_")).await.unwrap();
    assert_eq!(picker.names, ["batch_restored"]);
    assert!(picker.categories.is_empty());
    let group = load_group(&mut conn, None, "").await.unwrap();
    assert_eq!(group, picker);
    assert_eq!(
        c::table
            .find("batch_restored")
            .select((c::mime_type, c::archive_override, c::storage_key))
            .first::<(String, bool, Option<String>)>(&mut conn)
            .await
            .unwrap(),
        ("image/png".to_owned(), false, None),
    );
    for (id, expected) in [
        ("batch_restored", "old archive"),
        ("batch_remote", "remote group"),
    ] {
        let category = e::table
            .find(id)
            .select(e::category)
            .first::<Option<String>>(&mut conn)
            .await
            .unwrap();
        assert_eq!(category.as_deref(), Some(expected));
    }
    assert!(c::table
        .find("batch_archive_only")
        .select(c::name)
        .first::<String>(&mut conn)
        .await
        .optional()
        .unwrap()
        .is_none());

    storage::upsert(
        &mut conn,
        "batch_restored",
        "image/webp",
        "emojis/replace",
        &Default::default(),
    )
    .await
    .unwrap();
    let picker = load_page(&mut conn, "", Some("batch_restored"))
        .await
        .unwrap();
    assert_eq!(picker.names, ["batch_restored"]);
    assert!(picker.categories.is_empty());
}
