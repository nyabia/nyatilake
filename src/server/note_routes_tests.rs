use super::schema::{accounts, blocks, note_redrafts, note_revisions, notes, outbox, sessions};
use super::{auth, config, db, note_routes, posts, private_responses, CONFIG};
use crate::models::note_id::note_path_id;
use crate::server::note_row::NoteRow;
use chrono::{Duration, Utc};
use clap::Parser;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::server::axum::{
    http::{header, StatusCode},
    middleware,
};
use dioxus::server::{DioxusRouterExt, ServeConfig};
use serde_json::Value;
use uuid::Uuid;

const AP: &str = "application/activity+json";
const LD: &str = "application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"";
const HTML: &str = "text/html";
const BODY: &str = "Lifecycle original marker";
const EDIT: &str = "Lifecycle updated marker";

struct Http {
    base: String,
    client: reqwest::Client,
    cookie: String,
}

impl Http {
    async fn get(&self, path: &str, accept: &str, signed_in: bool) -> reqwest::Response {
        let mut request = self
            .client
            .get(format!("{}{path}", self.base))
            .header(header::ACCEPT, accept);
        if signed_in {
            request = request.header(header::COOKIE, &self.cookie);
        }
        request.send().await.unwrap()
    }
}

async fn json(response: reqwest::Response, status: StatusCode, mime: &str) -> Value {
    assert_eq!(response.status(), status, "{}", response.url());
    assert!(response.headers()[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with(mime));
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}

async fn unavailable(response: reqwest::Response, signed_in: bool) {
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "{}",
        response.url()
    );
    assert!(!response.headers().contains_key(header::LOCATION));
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert!(response.headers()[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with(HTML));
    let vary = response
        .headers()
        .get_all(header::VARY)
        .iter()
        .flat_map(|v| v.to_str().unwrap().split(','));
    let vary: Vec<_> = vary.map(str::trim).collect();
    assert!(vary.iter().any(|v| v.eq_ignore_ascii_case("Accept")));
    assert!(vary.iter().any(|v| v.eq_ignore_ascii_case("Cookie")));
    let body = response.text().await.unwrap();
    assert!(body.contains("글을 볼 수 없어요"));
    assert!(body.contains(if signed_in {
        "href=\"/app\""
    } else {
        "href=\"/login\""
    }));
    assert!(!body.contains(BODY) && !body.contains(EDIT));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn note_urls_keep_object_identity_and_do_not_disclose_inaccessible_redrafts() {
    CONFIG.get_or_init(|| config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    db::init_pool(&url, 4).await.unwrap();
    let mut conn = db::connection().await.unwrap();

    let owner = Uuid::new_v4().simple().to_string();
    let viewer = Uuid::new_v4().simple().to_string();
    for id in [&owner, &viewer] {
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let token = format!("{owner}{viewer}");
    diesel::insert_into(sessions::table)
        .values((
            sessions::token_hash.eq(auth::token_hash(&token)),
            sessions::account_id.eq(&viewer),
            sessions::expires_at.eq(Utc::now() + Duration::hours(1)),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let ids: [String; 7] = std::array::from_fn(|_| Uuid::now_v7().to_string());
    let [edited, old, fresh, gone, secret, narrowed, restricted] =
        ids.each_ref().map(String::as_str);
    let imported = format!("misskey-{}", Uuid::new_v4());
    let rows = [
        (edited, "public", None, false),
        (old, "home", Some(imported.as_str()), false),
        (fresh, "home", None, false),
        (gone, "public", None, true),
        (secret, "specified", None, true),
        (narrowed, "public", None, true),
        (restricted, "followers", None, false),
    ];
    for (id, visibility, imported, deleted) in rows {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(id),
                notes::author_id.eq(&owner),
                notes::audience_id.eq(&owner),
                notes::local_author.eq(true),
                notes::text.eq(BODY),
                notes::request_id.eq(id),
                notes::visibility.eq(visibility),
                notes::misskey_id.eq(imported),
                notes::deleted_at.eq(deleted.then(Utc::now)),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }

    let ssr = dioxus::server::axum::Router::new()
        .serve_api_application(ServeConfig::new(), crate::ui::App);
    let app = note_routes(ssr, true).layer(middleware::map_response(private_responses));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = Http {
        base: format!("http://{}", listener.local_addr().unwrap()),
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        cookie: format!("nyatilake_session={token}"),
    };
    let server =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await.unwrap() });
    let origin = super::config().public_url.trim_end_matches('/');
    let native = format!("/ap/notes/{edited}");
    let web = format!("/notes/{}", note_path_id(edited));
    let legacy = format!("/notes/{imported}");
    let legacy_activity = format!("{legacy}/activity");

    let before = json(http.get(&native, AP, false).await, StatusCode::OK, AP).await;
    assert_eq!(before["source"]["content"], BODY);
    let row = notes::table
        .find(edited)
        .select(NoteRow::as_select())
        .first(&mut conn)
        .await
        .unwrap();
    conn.transaction(async |conn| {
        posts::revisions::replace_locked(conn, &row, 0, Utc::now(), EDIT, None, false).await
    })
    .await
    .unwrap();
    for (path, accept) in [(&native, AP), (&web, LD)] {
        let updated = json(http.get(path, accept, false).await, StatusCode::OK, accept).await;
        assert_eq!(updated["id"], before["id"]);
        assert_eq!(updated["source"]["content"], EDIT);
        assert!(updated["updated"].is_string());
    }
    let page = http.get(&web, HTML, false).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.text().await.unwrap().contains(EDIT));

    let history_url = format!("{web}/history");
    let older_url = format!("{history_url}?before=2");
    let revisions: Vec<_> = (2..=21)
        .map(|revision| {
            (
                note_revisions::note_id.eq(edited),
                note_revisions::revision.eq(revision),
                note_revisions::revised_at.eq(Utc::now()),
                note_revisions::body.eq(format!("Lifecycle version {revision}")),
            )
        })
        .collect();
    diesel::insert_into(note_revisions::table)
        .values(revisions)
        .execute(&mut conn)
        .await
        .unwrap();
    let latest_history = http.get(&history_url, HTML, false).await;
    assert_eq!(latest_history.status(), StatusCode::OK);
    let has = |page: &scraper::Html, selector: &str| {
        page.select(&scraper::Selector::parse(selector).unwrap())
            .next()
            .is_some()
    };
    let latest_history = scraper::Html::parse_document(&latest_history.text().await.unwrap());
    assert!(has(
        &latest_history,
        "[data-revision='2'] [data-older-revision='1']"
    ));
    assert!(!has(&latest_history, "[data-revision='1']"));
    assert!(has(&latest_history, &format!("a[href='{older_url}']")));

    let older_history = http.get(&older_url, HTML, false).await;
    assert_eq!(older_history.status(), StatusCode::OK);
    let older_history = older_history.text().await.unwrap();
    assert!(older_history.contains(BODY));
    let older_history = scraper::Html::parse_document(&older_history);
    assert!(has(
        &older_history,
        "[data-revision='1'] [data-older-revision='0']"
    ));
    assert!(has(&older_history, "[data-revision='0']"));
    assert!(!has(&older_history, "[data-revision='2']"));

    let live = json(http.get(&legacy, AP, false).await, StatusCode::OK, AP).await;
    let create = json(
        http.get(&legacy_activity, AP, false).await,
        StatusCode::OK,
        AP,
    )
    .await;
    assert_eq!(live["id"], format!("{origin}{legacy}"));
    assert_eq!(create["id"], format!("{origin}{legacy_activity}"));
    assert_eq!(create["type"], "Create");
    let embedded_note = &create["object"];
    assert_eq!(embedded_note["type"], "Note");
    assert_eq!(embedded_note["id"], live["id"]);
    assert_eq!(embedded_note["source"]["content"], BODY);

    diesel::update(notes::table.find(old))
        .set(notes::deleted_at.eq(Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
    // The private-to-public receipt models a historical/malformed pair that
    // today's publication rules reject; the reader must reject it independently.
    for (source, target) in [(old, fresh), (secret, edited), (narrowed, restricted)] {
        diesel::insert_into(note_redrafts::table)
            .values((
                note_redrafts::source_id.eq(source),
                note_redrafts::replacement_id.eq(target),
                note_redrafts::request_id.eq(source),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let successor = format!("/notes/{}", note_path_id(fresh));
    let redirect = http.get(&legacy, HTML, false).await;
    assert_eq!(redirect.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(redirect.headers()[header::LOCATION], successor.as_str());
    assert_eq!(
        redirect.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(
        http.get(&successor, HTML, false).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(&legacy_activity, AP, false).await.status(),
        StatusCode::NOT_FOUND
    );

    let gone_uri = format!("/ap/notes/{gone}");
    for (path, accept) in [(legacy.as_str(), LD), (&gone_uri, AP)] {
        let response = http.get(path, accept, false).await;
        assert!(!response.headers().contains_key(header::LOCATION));
        let document = json(response, StatusCode::GONE, accept).await;
        assert_eq!(document["type"], "Tombstone");
        assert_eq!(document["id"], format!("{origin}{path}"));
        assert!(document.get("url").is_none() && document.get("content").is_none());
    }

    diesel::insert_into(blocks::table)
        .values((
            blocks::blocker_id.eq(&owner),
            blocks::blocked_id.eq(&viewer),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let missing = Uuid::now_v7().to_string();
    for id in [restricted, &missing, gone, secret, narrowed] {
        let path = format!("/notes/{}", note_path_id(id));
        unavailable(http.get(&path, HTML, false).await, false).await;
        if [restricted, secret, missing.as_str()].contains(&id) {
            for path in [path, format!("/ap/notes/{id}")] {
                let response = http.get(&path, AP, false).await;
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
                assert!(response.text().await.unwrap().is_empty());
            }
        }
    }
    unavailable(http.get(&legacy, HTML, true).await, true).await;
    unavailable(http.get(&web, HTML, true).await, true).await;
    let blocked_history = http.get(&older_url, HTML, true).await;
    assert_eq!(blocked_history.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        blocked_history.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let blocked_history = blocked_history.text().await.unwrap();
    assert!(!blocked_history.contains(BODY) && !blocked_history.contains(EDIT));
    let missing_page = format!("/notes/{}", note_path_id(&missing));
    unavailable(http.get(&missing_page, HTML, true).await, true).await;
    let invalid = http.get(&legacy, "image/png", false).await;
    assert_eq!(invalid.status(), StatusCode::NOT_ACCEPTABLE);
    assert!(!invalid.headers().contains_key(header::LOCATION));

    server.abort();
    diesel::delete(note_redrafts::table.filter(note_redrafts::source_id.eq_any(&ids)))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(outbox::table.filter(outbox::object_id.eq(edited)))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(notes::table.filter(notes::id.eq_any(&ids)))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(accounts::table.filter(accounts::id.eq_any([owner, viewer])))
        .execute(&mut conn)
        .await
        .unwrap();
}
