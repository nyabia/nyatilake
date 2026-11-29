//! Server-known remote emoji catalog. Rows are retained observations of
//! remote emoji from legacy assets, reaction icons, and stored ActivityPub
//! `Emoji` tags, grouped by canonical `(host, name)` by a database trigger.
//! Listing and detail are database-only; previews are separate same-origin
//! requests that read the managed cache and only fetch a peer for a row a
//! browser actually loads. Peer URLs never reach the page.

use super::super::{
    auth, config, db, federation,
    schema::known_remote_emojis,
};
use dioxus::prelude::ServerFnError;
use crate::models::{
    is_emoji_name, EmojiImport, EmojiMetadata, RemoteEmojiItem, RemoteEmojiPage,
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use url::Url;

const PAGE_SIZE: usize = 40;
const MAX_QUERY_CHARS: usize = 100;

/// One stored canonical source with the editable import metadata.
struct Stored {
    name: String,
    icon_url: String,
    category: Option<String>,
    aliases: Vec<String>,
    license: Option<String>,
    sensitive: bool,
    local_only: bool,
    allowed_roles: Vec<String>,
}

type StoredRow = (
    String,
    String,
    Option<String>,
    Vec<String>,
    Option<String>,
    bool,
    bool,
    Vec<String>,
);

pub async fn list(q: Option<String>, before: Option<String>) -> Result<RemoteEmojiPage, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 원격 이모지 목록을 볼 수 있습니다."));
    }
    // A cursor is a server-generated `page_key`; reject foreign shapes instead
    // of silently restarting from the first page.
    let before = before.as_deref().map(str::trim).unwrap_or_default();
    if !before.is_empty() && !is_page_key(before) {
        return Err(auth::error(400, "다음 페이지 위치가 올바르지 않습니다."));
    }
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > MAX_QUERY_CHARS) {
        return Ok(RemoteEmojiPage::default());
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, before, term).await.map_err(db::internal)
}

type PageRow = (String, String, String, Option<String>, String);

async fn load_page(
    conn: &mut AsyncPgConnection,
    before: &str,
    term: Option<&str>,
) -> QueryResult<RemoteEmojiPage> {
    use known_remote_emojis as k;
    let pattern = term.map(|term| format!("%{}%", term.to_ascii_lowercase()));
    let mut query = k::table
        .filter(k::page_key.gt(before))
        .select((k::page_key, k::host, k::name, k::category, k::icon_url))
        .order(k::page_key.asc())
        .limit(PAGE_SIZE as i64 + 1)
        .into_boxed();
    if let Some(pattern) = pattern {
        // `alias_text` is the lowercased joined aliases column; matching it
        // keeps alias search inside the typed DSL without an array unnest.
        query = query.filter(
            k::name
                .ilike(pattern.clone())
                .or(k::host.ilike(pattern.clone()))
                .or(k::alias_text.ilike(pattern)),
        );
    }
    let mut rows = query.load::<PageRow>(conn).await?;
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|row| row.0.clone())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|(_, host, name, category, icon_url)| RemoteEmojiItem {
            preview_url: safe_image_url(&icon_url).map(|_| preview_route(&host, &name)),
            host,
            name,
            category,
        })
        .collect();
    Ok(RemoteEmojiPage { items, next_cursor })
}

pub async fn detail(host: String, name: String) -> Result<EmojiImport, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 원격 이모지 정보를 볼 수 있습니다."));
    }
    let host = clean_host(&host).ok_or_else(|| auth::error(400, "서버 주소를 확인해 주세요."))?;
    require_name(&name)?;
    let mut conn = db::connection().await?;
    detail_for(&mut conn, &host, &name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "알려진 원격 이모지를 찾지 못했습니다."))
}

pub async fn import(
    host: String,
    name: String,
    input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지를 가져올 수 있습니다."));
    }
    let host = clean_host(&host).ok_or_else(|| auth::error(400, "서버 주소를 확인해 주세요."))?;
    require_name(&name)?;
    let mut conn = db::connection().await?;
    let url = source_url(&mut conn, &host, &name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "알려진 원격 이모지를 찾지 못했습니다."))?;
    drop(conn);
    // `input.name` is the editable destination; `input.url` is a draft hint
    // only, so the stored source address above is what gets fetched.
    super::admin::import_image(input, url).await
}

async fn detail_for(
    conn: &mut AsyncPgConnection,
    host: &str,
    name: &str,
) -> QueryResult<Option<EmojiImport>> {
    Ok(row_for(conn, &page_key(host, name))
        .await?
        .map(import_draft))
}

async fn source_url(
    conn: &mut AsyncPgConnection,
    host: &str,
    name: &str,
) -> QueryResult<Option<Url>> {
    Ok(row_for(conn, &page_key(host, name))
        .await?
        .and_then(|row| safe_image_url(&row.icon_url)))
}

async fn row_for(conn: &mut AsyncPgConnection, key: &str) -> QueryResult<Option<Stored>> {
    Ok(known_remote_emojis::table
        .find(key)
        .select((
            known_remote_emojis::name,
            known_remote_emojis::icon_url,
            known_remote_emojis::category,
            known_remote_emojis::aliases,
            known_remote_emojis::license,
            known_remote_emojis::sensitive,
            known_remote_emojis::local_only,
            known_remote_emojis::allowed_roles,
        ))
        .first::<StoredRow>(conn)
        .await
        .optional()?
        .map(|row| Stored {
            name: row.0,
            icon_url: row.1,
            category: row.2,
            aliases: row.3,
            license: row.4,
            sensitive: row.5,
            local_only: row.6,
            allowed_roles: row.7,
        }))
}

fn import_draft(row: Stored) -> EmojiImport {
    EmojiImport {
        name: row.name,
        url: row.icon_url,
        category: row.category,
        aliases: row.aliases,
        license: row.license,
        sensitive: row.sensitive,
        local_only: row.local_only,
        allowed_roles: row.allowed_roles,
    }
}

fn is_page_key(value: &str) -> bool {
    let Some((host, name)) = value.split_once('/') else {
        return false;
    };
    clean_host(host).is_some_and(|clean| clean == host)
        && is_emoji_name(name)
        && value.len() <= 401
}

fn page_key(host: &str, name: &str) -> String {
    format!("{}/{}", host.to_ascii_lowercase(), name)
}

fn preview_route(host: &str, name: &str) -> String {
    format!("/known-remote-emoji-icons/{host}/{name}")
}

fn require_name(name: &str) -> Result<(), ServerFnError> {
    if is_emoji_name(name) {
        Ok(())
    } else {
        Err(auth::error(400, "이모지 이름을 확인해 주세요."))
    }
}

fn clean_host(host: &str) -> Option<String> {
    let host = host.trim();
    let valid = !host.is_empty()
        && host.len() <= 300
        && !host
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '?' | '#'));
    valid.then(|| host.to_ascii_lowercase())
}

/// An image address this instance may fetch: the shared direct-HTTPS rule, or
/// an exact loopback origin configured for isolated fixtures.
fn safe_image_url(raw: &str) -> Option<Url> {
    if raw.len() > 2048 {
        return None;
    }
    if let Some(url) = federation::attachments::direct_https_url(raw) {
        return Some(url);
    }
    let url = Url::parse(raw).ok()?;
    config()
        .federation_test_origins
        .iter()
        .any(|fixture| {
            Url::parse(fixture)
                .ok()
                .is_some_and(|origin| origin.scheme() == url.scheme() && origin.origin() == url.origin())
        })
        .then_some(url)
}

/// Lazy same-origin preview: administrators only, the stored source only, and
/// the managed sanitized cache in front of any peer fetch.
pub async fn preview(
    Path((host, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let admin = auth::current_user_from_headers(&headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .is_some_and(|user| user.is_admin);
    if !admin || !is_emoji_name(&name) {
        return Err(StatusCode::NOT_FOUND);
    }
    let Some(host) = clean_host(&host) else {
        return Err(StatusCode::NOT_FOUND);
    };
    let key = page_key(&host, &name);
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let Some(url) = source_url(&mut conn, &host, &name)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    else {
        return Err(StatusCode::NOT_FOUND);
    };
    if !federation::policy::allowed(&mut conn, &url, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    drop(conn);
    // Admin-only viewing: restricted cohort, streamed through the app.
    let cached = super::super::remote_cache::get_or_fill(
        &format!("known-remote/{key}"),
        url.as_str(),
        super::super::remote_cache::Visibility::Restricted,
        super::fetch_remote_icon(url.clone()),
    )
    .await?;
    // Deliver only while the row still names the exact filled source.
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let current = row_for(&mut conn, &key)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let deliverable = current
        .as_ref()
        .is_some_and(|row| row.icon_url == url.as_str());
    drop(conn);
    if !deliverable {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(cached
        .respond(&headers, false)
        .await
        .unwrap_or_else(|status| status.into_response()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::schema::{
        accounts, custom_emojis, federation_actors, federation_objects, misskey_emoji_assets,
        notes, remote_reaction_emojis,
    };
    use diesel_async::AsyncConnection;

    #[test]
    fn preview_route_stays_same_origin() {
        assert_eq!(
            preview_route("Peer.Example", "cat"),
            "/known-remote-emoji-icons/Peer.Example/cat"
        );
    }

    #[test]
    fn page_cursor_shape_is_validated() {
        assert!(is_page_key("peer.example/cat"));
        assert!(is_page_key("127.0.0.1:8081/cat_1"));
        assert!(!is_page_key("peer.example"));
        assert!(!is_page_key("Peer.Example/cat"));
        assert!(!is_page_key("peer.example/cat-dog"));
        assert!(!is_page_key("peer.example/"));
        assert!(!is_page_key("/cat"));
    }

    #[test]
    fn hosts_are_normalized_and_names_validated() {
        assert_eq!(clean_host(" Peer.Example ").as_deref(), Some("peer.example"));
        assert_eq!(clean_host("peer.example:8081").as_deref(), Some("peer.example:8081"));
        assert_eq!(clean_host(""), None);
        assert_eq!(clean_host("peer/example"), None);
        assert!(require_name("cat_1").is_ok());
        assert!(require_name("cat-dog").is_err());
        assert!(require_name("").is_err());
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn canonical_retained_sources_page_and_keep_destination_separate() {
        use misskey_emoji_assets as e;
        use clap::Parser;
        crate::server::CONFIG.get_or_init(|| {
            crate::server::config::Config::parse_from([
                "test",
                "--federation-test-origins",
                "http://127.0.0.1:8081",
            ])
        });
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        diesel::insert_into(accounts::table)
            .values([
                ("kr_peer", "kr", Some("peer.example")),
                ("kr_peer2", "kr2", Some("peer2.example")),
                ("kr_fixture", "fx", Some("127.0.0.1:8081")),
            ]
            .map(|(id, username, host)| (
                accounts::id.eq(id),
                accounts::username.eq(username),
                accounts::display_name.eq(username),
                accounts::password_hash.eq("!"),
                accounts::host.eq(host),
            )))
            .execute(&mut conn)
            .await
            .unwrap();

        // Two hosts publish the same shortcode; the legacy rows carry the
        // editable metadata an import form needs.
        diesel::insert_into(e::table)
            .values([
                ("kr_cat_1", "cat", "peer.example", "https://peer.example/emoji/cat.png",
                    Some("cats"), vec!["neko".to_owned()], Some("CC-BY 4.0"), false, true,
                    vec!["artist".to_owned()]),
                ("kr_cat_2", "cat", "peer2.example", "https://peer2.example/emoji/cat.png",
                    None, Vec::<String>::new(), None, true, false, Vec::<String>::new()),
                ("kr_fx_cat", "cat", "127.0.0.1:8081", "http://127.0.0.1:8081/emoji/cat.png",
                    Some("fixture"), Vec::<String>::new(), None, false, false, Vec::<String>::new()),
            ]
            .map(|(old_id, name, host, url, category, aliases, license, sensitive, local_only, roles)| (
                e::old_id.eq(old_id),
                e::name.eq(name),
                e::host.eq(host),
                e::original_url.eq(url),
                e::category.eq(category),
                e::aliases.eq(aliases),
                e::license.eq(license),
                e::sensitive.eq(sensitive),
                e::local_only.eq(local_only),
                e::allowed_roles.eq(roles),
            )))
            .execute(&mut conn)
            .await
            .unwrap();

        // A reaction icon and live tags must not override the legacy source,
        // and a tag-only pair is still catalogued.
        diesel::insert_into(remote_reaction_emojis::table)
            .values([
                ("kr_react_cat", ":cat@peer.example:", "https://cdn.example/reaction-cat.gif"),
                ("kr_react_dog", ":dog@peer.example:", "https://cdn.example/reaction-dog.png"),
            ]
            .map(|(id, key, url)| (
                remote_reaction_emojis::reaction_key.eq(key),
                remote_reaction_emojis::icon_id.eq(id),
                remote_reaction_emojis::icon_url.eq(url),
            )))
            .execute(&mut conn)
            .await
            .unwrap();

        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq("kr_peer"),
                federation_actors::actor_uri.eq("https://peer.example/actor"),
                federation_actors::inbox_uri.eq("https://peer.example/inbox"),
                federation_actors::public_key_id.eq("https://peer.example/actor#key"),
                federation_actors::public_key.eq("key"),
                federation_actors::raw_json.eq(serde_json::json!({"tag":[
                    {"type":"Emoji","name":"bird","icon":{"type":"Image","url":"https://peer.example/emoji/bird.png"}},
                    {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://peer.example/emoji/other-cat.png"}}
                ]})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        // A followers-only note still contributes its public Emoji tags: the
        // catalog lists the emoji's own reach, never the note or audience.
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("kr_note"),
                notes::author_id.eq("kr_peer"),
                notes::audience_id.eq("kr_peer"),
                notes::text.eq(":fish: :cat:"),
                notes::visibility.eq("followers"),
                notes::request_id.eq("https://peer.example/notes/1"),
                notes::local_author.eq(false),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_objects::table)
            .values((
                federation_objects::object_uri.eq("https://peer.example/notes/1"),
                federation_objects::note_id.eq("kr_note"),
                federation_objects::actor_id.eq("kr_peer"),
                federation_objects::raw_json.eq(serde_json::json!({"tag":[
                    // Duplicate tags for one shortcode must resolve to the
                    // first declaration instead of updating the same key twice.
                    {"type":"Emoji","name":"fish","icon":{"type":"Image","url":"https://peer.example/emoji/fish.png"}},
                    {"type":"Emoji","name":"fish","icon":{"type":"Image","url":"https://peer.example/emoji/fish-2.png"}},
                    {"type":"Emoji","name":"cat","icon":{"type":"Image","url":"https://peer.example/emoji/note-cat.png"}},
                    // Missing URL: skipped, not a NOT NULL violation.
                    {"type":"Emoji","name":"ghost","icon":{"type":"Image"}}
                ]})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let page = load_page(&mut conn, "", None).await.unwrap();
        let pairs: Vec<_> = page.items.iter().map(|i| (i.host.as_str(), i.name.as_str())).collect();
        assert_eq!(pairs, [
            ("127.0.0.1:8081", "cat"),
            ("peer.example", "bird"),
            ("peer.example", "cat"),
            ("peer.example", "dog"),
            ("peer.example", "fish"),
            ("peer2.example", "cat"),
        ]);
        assert!(page.next_cursor.is_none());
        // The duplicate `fish` tag keeps the first icon and `ghost` is absent.
        assert!(!page.items.iter().any(|i| i.name == "ghost"));
        assert_eq!(
            source_url(&mut conn, "peer.example", "fish").await.unwrap().unwrap().as_str(),
            "https://peer.example/emoji/fish.png"
        );
        let cat = &page.items[2];
        assert_eq!(cat.category.as_deref(), Some("cats"));
        assert_eq!(
            cat.preview_url.as_deref(),
            Some("/known-remote-emoji-icons/peer.example/cat")
        );
        // A loopback source is previewed only when the fixture origin is
        // configured; either way the route stays same-origin when offered.
        if let Some(preview) = page.items[0].preview_url.as_deref() {
            assert_eq!(preview, "/known-remote-emoji-icons/127.0.0.1:8081/cat");
        }

        let draft = detail_for(&mut conn, "peer.example", "cat").await.unwrap().unwrap();
        assert_eq!(draft.name, "cat");
        assert_eq!(draft.url, "https://peer.example/emoji/cat.png");
        assert_eq!(draft.category.as_deref(), Some("cats"));
        assert_eq!(draft.aliases, ["neko"]);
        assert_eq!(draft.license.as_deref(), Some("CC-BY 4.0"));
        assert!(draft.local_only && !draft.sensitive);
        assert_eq!(draft.allowed_roles, ["artist"]);
        assert!(detail_for(&mut conn, "peer2.example", "cat").await.unwrap().unwrap().sensitive);

        // The stored source, never a draft URL, resolves the import.
        let url = source_url(&mut conn, "peer.example", "cat").await.unwrap().unwrap();
        assert_eq!(url.as_str(), "https://peer.example/emoji/cat.png");
        assert_eq!(
            source_url(&mut conn, "peer.example", "dog").await.unwrap().unwrap().as_str(),
            "https://cdn.example/reaction-dog.png"
        );
        assert!(source_url(&mut conn, "peer.example", "missing").await.unwrap().is_none());

        // Search by shortcode, server, and alias; pagination is deterministic.
        let search = load_page(&mut conn, "", Some("neko")).await.unwrap();
        assert_eq!(search.items.len(), 1);
        assert_eq!(search.items[0].host, "peer.example");
        let by_host = load_page(&mut conn, "", Some("peer2.example")).await.unwrap();
        assert_eq!(by_host.items.len(), 1);
        assert_eq!(by_host.items[0].name, "cat");
        let none = load_page(&mut conn, "", Some("absent")).await.unwrap();
        assert!(none.items.is_empty());

        let names: Vec<_> = (0..45).map(|i| format!("page_{i:02}")).collect();
        diesel::insert_into(e::table)
            .values(names.iter().map(|name| (
                e::old_id.eq(format!("kr_{name}")),
                e::name.eq(name),
                e::host.eq("peer2.example"),
                e::original_url.eq(format!("https://peer2.example/emoji/{name}.png")),
                e::aliases.eq(Vec::<String>::new()),
                e::allowed_roles.eq(Vec::<String>::new()),
                e::sensitive.eq(false),
                e::local_only.eq(false),
            )).collect::<Vec<_>>())
            .execute(&mut conn)
            .await
            .unwrap();
        let first = load_page(&mut conn, "", Some("page_")).await.unwrap();
        assert_eq!(first.items.len(), PAGE_SIZE);
        let cursor = first.next_cursor.clone().unwrap();
        assert_eq!(cursor, "peer2.example/page_39");
        let tail = load_page(&mut conn, &cursor, Some("page_")).await.unwrap();
        assert_eq!(tail.items.len(), 5);
        assert_eq!(tail.items[0].name, "page_40");
        assert!(tail.next_cursor.is_none());

        // Local collisions are never overwritten by an import.
        diesel::insert_into(custom_emojis::table)
            .values((custom_emojis::name.eq("rc_local_collision"), custom_emojis::mime_type.eq("image/png")))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(super::super::storage::ensure_name_free(&mut conn, "rc_local_collision").await.is_err());
        assert!(super::super::storage::ensure_name_free(&mut conn, "dog").await.is_ok());

        // Deleting the note withdraws its note-tag-only rows but keeps the
        // legacy/reaction sources for the same pairs.
        diesel::update(notes::table.find("kr_note"))
            .set(notes::deleted_at.eq(diesel::dsl::now))
            .execute(&mut conn)
            .await
            .unwrap();
        let after_delete = load_page(&mut conn, "", Some("fish")).await.unwrap();
        assert!(after_delete.items.is_empty());
        assert_eq!(
            source_url(&mut conn, "peer.example", "cat").await.unwrap().unwrap().as_str(),
            "https://peer.example/emoji/cat.png"
        );

        // Suspending the author withdraws its actor tags and note tags, while
        // the reaction icon for the same pair survives.
        diesel::update(accounts::table.find("kr_peer"))
            .set(accounts::is_suspended.eq(true))
            .execute(&mut conn)
            .await
            .unwrap();
        let suspended = load_page(&mut conn, "", Some("bird")).await.unwrap();
        assert!(suspended.items.is_empty());
        // A reaction icon carries no account, so it survives suspension.
        assert_eq!(load_page(&mut conn, "", Some("dog")).await.unwrap().items.len(), 1);
        assert_eq!(
            source_url(&mut conn, "peer.example", "cat").await.unwrap().unwrap().as_str(),
            "https://peer.example/emoji/cat.png"
        );
    }
}
