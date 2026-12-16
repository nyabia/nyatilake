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
    assert!(store::reserve(&mut conn, url, 1).await.unwrap());
    assert!(!store::reserve(&mut conn, url, 1).await.unwrap());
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

    let next = "https://cache.example.org/next";
    assert!(!store::reserve(&mut conn, next, 0).await.unwrap());
    assert_eq!(
        store::load(&mut conn, vec![url]).await.unwrap()[url].title,
        "Cached"
    );

    let expires = chrono::Utc::now() + chrono::Duration::hours(1);
    let rows: Vec<_> = (0..1024)
        .map(|i| {
            (
                c::url.eq(format!("https://cache.example.org/{i}")),
                c::expires_at.eq(expires),
            )
        })
        .collect();
    diesel::insert_into(c::table)
        .values(&rows)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(store::reserve(&mut conn, next, 50_000).await.unwrap());
    assert_eq!(
        c::table.count().get_result::<i64>(&mut conn).await.unwrap(),
        1026
    );

    let newest = "https://cache.example.org/newest";
    assert!(store::reserve(&mut conn, newest, 2).await.unwrap());
    assert_eq!(
        c::table.count().get_result::<i64>(&mut conn).await.unwrap(),
        2
    );
    assert!(!store::reserve(&mut conn, newest, 2).await.unwrap());
    assert_eq!(
        store::load(&mut conn, vec![url]).await.unwrap()[url].title,
        "Cached"
    );

    diesel::update(c::table.find(url))
        .set(c::expires_at.eq(chrono::Utc::now() - chrono::Duration::minutes(1)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(store::load(&mut conn, vec![url]).await.unwrap().is_empty());
    assert!(store::reserve(&mut conn, url, 1).await.unwrap());
    assert_eq!(
        c::table.count().get_result::<i64>(&mut conn).await.unwrap(),
        1
    );
}

#[test]
fn link_card_plaintext_finds_bare_links_not_mfm_targets_or_source_suffix() {
    let plain = |s| first_plain(s, |url| Url::parse(url).ok());
    assert_eq!(plain("plain [label](https://outside.example.org/hidden) then (https://outside.example.org/story).")
        .unwrap().path(), "/story");
    assert!(plain("No body link\n\nhttps://outside.example.org/quoted-source").is_none());
}

#[test]
fn link_card_uses_visible_links_not_silent_code_sources_or_youtube() {
    use crate::models::note_html::HtmlBlock;

    let policy = Destinations {
        app: Url::parse("https://social.example.org").unwrap(),
        storage: Vec::new(),
        fixtures: Vec::new(),
    };
    let pick = |text, mfm, html| first(text, mfm, html, |url| policy.candidate(url));
    let accepted = "https://public.example.org/story";
    let mfm = format!(
        "?[silent](https://public.example.org/silent) `https://public.example.org/code` \
         https://youtu.be/dQw4w9WgXcQ {accepted} https://public.example.org/second"
    );
    assert_eq!(pick(&mfm, true, None).unwrap().as_str(), accepted);
    let body = HtmlBody {
        blocks: vec![
            HtmlBlock::Source {
                url: "https://public.example.org/quote".into(),
            },
            HtmlBlock::Code {
                text: "https://public.example.org/code".into(),
            },
        ],
    };
    assert!(pick(accepted, false, Some(&body)).is_none());
}

#[tokio::test]
#[ignore = "requires an isolated migrated NYATILAKE_TEST_DATABASE_URL"]
async fn link_card_url_only_fallback_respects_guest_and_host_policy() {
    use crate::server::{
        note_row::NoteRow,
        posts::hydration::hydrate,
        schema::{accounts, federation_domain_rules, site_settings},
    };
    use clap::Parser as _;
    use diesel_async::AsyncConnection;
    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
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
    let public_url = "https://preview-card.example.org/story";
    let denied_url = "https://blocked-preview.example.org/story";
    for (id, scope, cw, quote, text) in [
        ("card_public", "public", None, None, public_url),
        ("card_home", "home", None, None, public_url),
        ("card_followers", "followers", None, None, public_url),
        ("card_direct", "specified", None, None, public_url),
        ("card_warning", "public", Some("CW"), None, public_url),
        (
            "card_quote",
            "public",
            None,
            Some("card_public"),
            public_url,
        ),
        ("card_blocked", "public", None, None, denied_url),
    ] {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(id),
                notes::request_id.eq(id),
                notes::author_id.eq(owner),
                notes::audience_id.eq(owner),
                notes::text.eq(text),
                notes::visibility.eq(scope),
                notes::cw.eq(cw),
                notes::renote_of.eq(quote),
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
        .set((
            site_settings::guest_content.eq("local"),
            site_settings::federation_mode.eq("all"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(federation_domain_rules::table)
        .values((
            federation_domain_rules::rule.eq("blocked"),
            federation_domain_rules::host.eq("blocked-preview.example.org"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        eligible()
            .order(notes::id)
            .load::<String>(&mut conn)
            .await
            .unwrap(),
        ["card_blocked", "card_public"]
    );

    let rows = note_access::visible_notes(Some(owner))
        .filter(notes::author_id.eq(owner))
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .unwrap();
    let projected = hydrate(&mut conn, rows.clone(), Some(owner)).await.unwrap();
    let mut cards = projected
        .iter()
        .filter_map(|note| note.link_card.as_ref().map(|card| (&note.id, card)));
    let (id, card) = cards
        .next()
        .expect("the permitted link has an offline fallback");
    assert_eq!(id, "card_public");
    assert_eq!(card.title, "preview-card.example.org");
    assert_eq!(card.url, public_url);
    assert!(card.description.is_empty());
    assert!(card.thumbnail.is_none());
    assert!(cards.next().is_none());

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
    assert!(hydrate(&mut conn, rows, Some(owner))
        .await
        .unwrap()
        .iter()
        .all(|note| note.link_card.is_none()));
}
