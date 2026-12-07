use super::*;
use crate::extensions::Manifest;

#[test]
fn link_card_rejects_internal_and_credentialed_links_without_resolution() {
    let mut policy = Destinations {
        app: Url::parse("https://social.example.org").unwrap(),
        storage: vec![Url::parse("https://assets.example.org").unwrap()],
        fixtures: vec!["http://127.0.0.1:9744".into()],
    };
    for url in [
        "http://outside.example.com/page",
        "https://localhost/",
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://inside.internal/",
        "https://outside.example.com:8080/",
        "https://name@outside.example.com/",
        "https://outside.example.com/?token=x",
        "https://outside.example.com/#fragment",
        "https://social.example.org./n",
        "https://assets.example.org/image",
        "http://127.0.0.1:9744/page",
        "https://youtu.be/dQw4w9WgXcQ",
    ] {
        assert!(policy.candidate(url).is_none(), "{url}");
    }
    assert!(policy
        .candidate("https://outside.example.com/page")
        .is_some());
    policy.app = Url::parse("http://127.0.0.1:8888").unwrap();
    assert!(policy.candidate("http://127.0.0.1:9744/page").is_some());
    assert!(policy.candidate("http://127.0.0.1:9745/page").is_none());
}

#[test]
fn link_card_sample_only_matches_declared_artwork_path_and_requires_grant() {
    let raw = include_bytes!("../../../plugins/pixiv-card/manifest.json");
    let provider = Manifest::parse(raw).unwrap().link_preview.unwrap();
    let match_url = |s| provider.title(&Url::parse(s).unwrap());
    assert_eq!(
        match_url("https://www.pixiv.net/artworks/42").as_deref(),
        Some("Pixiv 작품 #42")
    );
    assert_eq!(
        match_url("https://www.pixiv.net.other.example/artworks/42"),
        None
    );
    assert_eq!(match_url("https://www.pixiv.net/artworks/42/details"), None);
    assert_eq!(
        match_url("https://www.pixiv.net/artworks/42?token=private"),
        None
    );
    let mut manifest: serde_json::Value = serde_json::from_slice(raw).unwrap();
    manifest["capabilities"] = serde_json::json!([]);
    assert!(Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).is_err());
}

#[tokio::test]
#[ignore = "requires an isolated migrated NYATILAKE_TEST_DATABASE_URL"]
async fn link_card_shared_cache_denies_repeat_fetch_and_expires() {
    use diesel_async::AsyncConnection;
    use store::link_cards as c;
    let db = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let mut conn = AsyncPgConnection::establish(&db).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let url = "https://cache.example.org/story";
    assert!(store::reserve(&mut conn, url).await.unwrap());
    assert!(!store::reserve(&mut conn, url).await.unwrap());
    assert!(store::load(&mut conn, vec![url]).await.unwrap().is_empty());
    store::save(
        &mut conn,
        url,
        fetch::Metadata {
            title: "Cached".into(),
            description: "Summary".into(),
            thumbnail: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        store::load(&mut conn, vec![url]).await.unwrap()[url].0,
        "Cached"
    );
    diesel::update(c::table.find(url))
        .set(c::expires_at.eq(chrono::Utc::now() - chrono::Duration::minutes(1)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(store::load(&mut conn, vec![url]).await.unwrap().is_empty());
    assert!(store::reserve(&mut conn, url).await.unwrap());
}

#[test]
fn link_card_plaintext_finds_bare_links_not_mfm_targets_or_source_suffix() {
    let plain = |s| first_plain(s, |url| Url::parse(url).ok());
    assert_eq!(plain("plain [label](https://outside.example.org/hidden) then (https://outside.example.org/story).")
        .unwrap().path(), "/story");
    assert!(plain("No body link\n\nhttps://outside.example.org/quoted-source").is_none());
}

#[tokio::test]
#[ignore = "requires an isolated migrated NYATILAKE_TEST_DATABASE_URL"]
async fn link_card_guest_policy_is_applied_before_worker_can_see_a_url() {
    use crate::server::schema::{accounts, site_settings};
    use diesel_async::AsyncConnection;
    let mut conn =
        AsyncPgConnection::establish(&std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
    conn.begin_test_transaction().await.unwrap();
    let owner = "card_guest_author";
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(owner),
            accounts::username.eq(owner),
            accounts::password_hash.eq("!"),
            accounts::display_name.eq("Card author"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    for (id, scope, cw) in [
        ("card_public", "public", None),
        ("card_home", "home", None),
        ("card_followers", "followers", None),
        ("card_direct", "specified", None),
        ("card_warning", "public", Some("CW")),
    ] {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(id),
                notes::request_id.eq(id),
                notes::author_id.eq(owner),
                notes::audience_id.eq(owner),
                notes::text.eq("Fixture URL"),
                notes::visibility.eq(scope),
                notes::cw.eq(cw),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let eligible = || {
        guest_notes()
            .filter(notes::author_id.eq(owner))
            .select(notes::id)
    };
    diesel::update(site_settings::table.find(true))
        .set(site_settings::guest_content.eq("local"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        eligible().load::<String>(&mut conn).await.unwrap(),
        ["card_public"]
    );
    diesel::update(site_settings::table.find(true))
        .set(site_settings::guest_content.eq("none"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(eligible()
        .load::<String>(&mut conn)
        .await
        .unwrap()
        .is_empty());
}
