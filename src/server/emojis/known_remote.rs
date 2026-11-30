//! Server-known remote emoji catalog. Rows are retained observations of
//! remote emoji from legacy assets, reaction icons, and stored ActivityPub
//! `Emoji` tags, grouped by canonical `(host, name)` by a database trigger.
//! Listing and detail are database-only; previews are separate same-origin
//! requests that read the managed cache and only fetch a peer for a row a
//! browser actually loads. Peer URLs never reach the page.

use super::super::{
    auth, config, db, federation,
    schema::known_remote_emojis,
    sql::{lower, strpos},
};
use dioxus::prelude::ServerFnError;
use crate::models::{
    is_emoji_name, EmojiImport, EmojiMetadata, RemoteEmojiItem, RemoteEmojiPage,
};
use diesel::{dsl::case_when, prelude::*, sql_types::Int4};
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
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    let before = parse_cursor(before.as_deref().unwrap_or_default().trim(), term.is_some())
        .ok_or_else(|| auth::error(400, "다음 페이지 위치가 올바르지 않습니다."))?;
    if term.is_some_and(|term| term.chars().count() > MAX_QUERY_CHARS) {
        return Ok(RemoteEmojiPage::default());
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, before, term).await.map_err(db::internal)
}

type PageRow = (String, String, String, Option<String>, String);

#[derive(Debug, Default, PartialEq, Eq)]
struct PageCursor<'a> {
    rank: Option<i32>,
    key: &'a str,
}

fn parse_cursor(value: &str, searching: bool) -> Option<PageCursor<'_>> {
    if value.is_empty() {
        return Some(PageCursor::default());
    }
    // Bare keys remain valid for browsing. A pre-ranking search cursor
    // describes a different ordering and cannot resume a ranked search.
    if !searching {
        return is_page_key(value).then_some(PageCursor { rank: None, key: value });
    }
    let (rank, key) = value.split_once('/')?;
    let rank = match rank.as_bytes() {
        [digit @ b'0'..=b'4'] => i32::from(*digit - b'0'),
        _ => return None,
    };
    is_page_key(key).then_some(PageCursor { rank: Some(rank), key })
}

async fn load_page(
    conn: &mut AsyncPgConnection,
    before: PageCursor<'_>,
    term: Option<&str>,
) -> QueryResult<RemoteEmojiPage> {
    use known_remote_emojis as k;
    let columns = (k::page_key, k::host, k::name, k::category, k::icon_url);
    let limit = PAGE_SIZE as i64 + 1;
    let mut rows = if let Some(term) = term {
        // PostgreSQL folds both the query and stored text consistently.
        // `strpos` treats `_`, `%`, and `\` literally, unlike ILIKE.
        let name_position = || strpos(lower(k::name), lower(term));
        let alias_matches = || strpos(k::alias_text, lower(term)).gt(0);
        let rank = || {
            case_when::<_, _, Int4>(lower(k::name).eq(lower(term)), 0)
                .when(name_position().eq(1), 1)
                .when(name_position().gt(0), 2)
                .when(alias_matches(), 3)
                .otherwise(4)
        };
        let mut query = k::table
            .filter(
                name_position()
                    .gt(0)
                    .or(alias_matches())
                    .or(strpos(lower(k::host), lower(term)).gt(0)),
            )
            .select((columns, rank()))
            .order((rank(), k::page_key.asc()))
            .limit(limit)
            .into_boxed();
        if let Some(bound) = before.rank {
            query = query.filter(
                rank()
                    .gt(bound)
                    .or(rank().eq(bound).and(k::page_key.gt(before.key))),
            );
        }
        query.load::<(PageRow, i32)>(conn).await?
    } else {
        k::table
            .filter(k::page_key.gt(before.key))
            .select((columns, 0_i32.into_sql::<Int4>()))
            .order(k::page_key.asc())
            .limit(limit)
            .load::<(PageRow, i32)>(conn)
            .await?
    };
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last_mut().map(|((key, ..), rank)| {
            if term.is_some() {
                format!("{rank}/{key}")
            } else {
                std::mem::take(key)
            }
        })
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|((_, host, name, category, icon_url), _)| RemoteEmojiItem {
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
        assert_eq!(parse_cursor("", true), Some(PageCursor::default()));
        assert_eq!(
            parse_cursor("127.0.0.1:8081/cat_1", false),
            Some(PageCursor { rank: None, key: "127.0.0.1:8081/cat_1" })
        );
        assert_eq!(
            parse_cursor("2/127.0.0.1:8081/cat_1", true),
            Some(PageCursor { rank: Some(2), key: "127.0.0.1:8081/cat_1" })
        );
        assert!(parse_cursor("peer.example/cat", true).is_none());
        assert!(parse_cursor("2/peer.example/cat", false).is_none());
        assert!(parse_cursor("5/peer.example/cat", true).is_none());
        assert!(parse_cursor("02/peer.example/cat", true).is_none());
        assert!(parse_cursor("2/peer.example/cat-dog", true).is_none());
        for invalid in ["peer.example", "Peer.Example/cat", "peer.example/", "/cat"] {
            assert!(parse_cursor(invalid, false).is_none());
        }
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

        let page = load_page(&mut conn, PageCursor::default(), None).await.unwrap();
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
        let search = load_page(&mut conn, PageCursor::default(), Some("neko")).await.unwrap();
        assert_eq!(search.items.len(), 1);
        assert_eq!(search.items[0].host, "peer.example");
        let by_host = load_page(&mut conn, PageCursor::default(), Some("peer2.example")).await.unwrap();
        assert_eq!(by_host.items.len(), 1);
        assert_eq!(by_host.items[0].name, "cat");
        let none = load_page(&mut conn, PageCursor::default(), Some("absent")).await.unwrap();
        assert!(none.items.is_empty());

        let names: Vec<_> = (0..40).map(|i| format!("page_{i:02}")).collect();
        let assets = names
            .iter()
            .map(|name| (name.as_str(), "peer2.example", Vec::<&str>::new()))
            .chain([
                ("Page", "z.example", vec![]),
                ("xpage_yes", "a.example", vec!["Page"]),
                ("zpagex", "a.example", vec![]),
                ("alias", "page.example", vec!["Page", "50%"]),
                ("host_only", "page.example", vec![]),
            ]);
        diesel::insert_into(e::table)
            .values(assets.map(|(name, host, aliases)| (
                e::old_id.eq(format!("kr_{name}")),
                e::name.eq(name),
                e::host.eq(host),
                e::original_url.eq(format!("https://{host}/emoji/{name}.png")),
                e::aliases.eq(aliases),
                e::allowed_roles.eq(Vec::<String>::new()),
                e::sensitive.eq(false),
                e::local_only.eq(false),
            )).collect::<Vec<_>>())
            .execute(&mut conn)
            .await
            .unwrap();

        let first = load_page(&mut conn, PageCursor::default(), Some("PAGE")).await.unwrap();
        assert!(first.items.iter().map(|i| i.name.as_str()).eq(
            std::iter::once("Page").chain(names[..39].iter().map(String::as_str))
        ));
        let cursor = first.next_cursor.unwrap();
        assert_eq!(cursor, "1/peer2.example/page_38");
        let tail = load_page(&mut conn, parse_cursor(&cursor, true).unwrap(), Some("PAGE"))
            .await
            .unwrap();
        // We must not drop worse ranks whose keys sort before the cursor.
        assert!(tail.items.iter().map(|i| i.name.as_str()).eq([
            "page_39", "xpage_yes", "zpagex", "alias", "host_only",
        ]));
        assert!(tail.next_cursor.is_none());

        let first = load_page(&mut conn, PageCursor::default(), Some("page_")).await.unwrap();
        assert!(first.items.iter().map(|i| i.name.as_str()).eq(names.iter().map(String::as_str)));
        let cursor = first.next_cursor.unwrap();
        assert_eq!(cursor, "1/peer2.example/page_39");
        let tail = load_page(&mut conn, parse_cursor(&cursor, true).unwrap(), Some("page_"))
            .await
            .unwrap();
        assert!(tail.items.iter().map(|i| i.name.as_str()).eq(["xpage_yes"]));
        assert!(tail.next_cursor.is_none());
        let percent = load_page(&mut conn, PageCursor::default(), Some("%")).await.unwrap();
        assert!(percent.items.iter().map(|i| i.name.as_str()).eq(["alias"]));

        let browse = load_page(&mut conn, PageCursor::default(), None).await.unwrap();
        let cursor = browse.next_cursor.unwrap();
        assert_eq!(cursor, "peer2.example/page_29");
        let tail = load_page(&mut conn, parse_cursor(&cursor, false).unwrap(), None)
            .await
            .unwrap();
        assert!(tail.items.iter().map(|i| i.name.as_str()).eq(
            names[30..].iter().map(String::as_str).chain(["Page"])
        ));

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
        let after_delete = load_page(&mut conn, PageCursor::default(), Some("fish")).await.unwrap();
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
        let suspended = load_page(&mut conn, PageCursor::default(), Some("bird")).await.unwrap();
        assert!(suspended.items.is_empty());
        // A reaction icon carries no account, so it survives suspension.
        assert_eq!(load_page(&mut conn, PageCursor::default(), Some("dog")).await.unwrap().items.len(), 1);
        assert_eq!(
            source_url(&mut conn, "peer.example", "cat").await.unwrap().unwrap().as_str(),
            "https://peer.example/emoji/cat.png"
        );
    }
}
