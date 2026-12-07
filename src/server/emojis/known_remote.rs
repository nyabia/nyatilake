//! Server-known remote emoji catalog. Rows are retained observations of
//! remote emoji from legacy assets, reaction icons, and stored ActivityPub
//! `Emoji` tags, grouped by canonical `(host, name)` by a database trigger.
//! Listing stays database-only. An explicit detail may look up the license
//! at the source peer; previews use separate same-origin routes and the
//! restricted managed cache.

mod attribution;

use self::attribution::{cached_license, legacy_original, observed_license, retain_license};
use super::super::{
    auth, config, db, federation,
    schema::known_remote_emojis,
    sql::{lower, strpos},
};
use crate::models::emoji::{
    is_emoji_name, EmojiImport, EmojiMetadata, RemoteEmojiItem, RemoteEmojiPage,
};
use diesel::{dsl::case_when, prelude::*, sql_types::Int4};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use dioxus::server::axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use url::Url;

const PAGE_SIZE: usize = 40;
const MAX_QUERY_CHARS: usize = 100;

/// One stored canonical source with the editable import metadata.
#[derive(Queryable)]
struct Stored {
    name: String,
    icon_url: String,
    category: Option<String>,
    aliases: Vec<String>,
    license: Option<String>,
    sensitive: bool,
    local_only: bool,
    allowed_roles: Vec<String>,
    source_rank: i16,
    source_id: String,
}

pub async fn list(
    q: Option<String>,
    before: Option<String>,
) -> Result<RemoteEmojiPage, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(
            403,
            "관리자만 원격 이모지 목록을 볼 수 있습니다.",
        ));
    }
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    let before = parse_cursor(before.as_deref().unwrap_or_default().trim(), term.is_some())
        .ok_or_else(|| auth::error(400, "다음 페이지 위치가 올바르지 않습니다."))?;
    if term.is_some_and(|term| term.chars().count() > MAX_QUERY_CHARS) {
        return Ok(RemoteEmojiPage::default());
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, before, term)
        .await
        .map_err(db::internal)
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
        return is_page_key(value).then_some(PageCursor {
            rank: None,
            key: value,
        });
    }
    let (rank, key) = value.split_once('/')?;
    let rank = match rank.as_bytes() {
        [digit @ b'0'..=b'4'] => i32::from(*digit - b'0'),
        _ => return None,
    };
    is_page_key(key).then_some(PageCursor {
        rank: Some(rank),
        key,
    })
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
        return Err(auth::error(
            403,
            "관리자만 원격 이모지 정보를 볼 수 있습니다.",
        ));
    }
    let host = clean_host(&host).ok_or_else(|| auth::error(400, "서버 주소를 확인해 주세요."))?;
    require_name(&name)?;
    let key = page_key(&host, &name);
    let mut conn = db::connection().await?;
    let draft = detail_for(&mut conn, &host, &key)
        .await
        .map_err(db::internal)?
        .ok_or_else(missing_source)?;
    drop(conn);
    if draft.license.is_some() {
        return Ok(draft);
    }
    let Some(license) = super::remote_import::known_license(&host, &name, &draft.url).await else {
        return Ok(draft);
    };
    let mut conn = db::connection().await?;
    let mut current = detail_for(&mut conn, &host, &key)
        .await
        .map_err(db::internal)?
        .ok_or_else(missing_source)?;
    if current.license.is_none() && current.url == draft.url {
        current.license = Some(
            retain_license(&mut conn, &key, &current.url, license)
                .await
                .map_err(db::internal)?,
        );
    }
    Ok(current)
}

pub async fn import(
    host: String,
    name: String,
    mut input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지를 가져올 수 있습니다."));
    }
    let host = clean_host(&host).ok_or_else(|| auth::error(400, "서버 주소를 확인해 주세요."))?;
    require_name(&name)?;
    let mut conn = db::connection().await?;
    let key = page_key(&host, &name);
    let row = row_for(&mut conn, &key)
        .await
        .map_err(db::internal)?
        .ok_or_else(missing_source)?;
    let url = safe_image_url(&row.icon_url).ok_or_else(missing_source)?;
    let original = legacy_original(&mut conn, &host, &row)
        .await
        .map_err(db::internal)?;
    let original = original.as_deref().unwrap_or(&row.icon_url);
    // A reviewed license belongs to the reviewed original, even if the
    // canonical download address has changed since opening the editor.
    if !input.url.is_empty() && input.url != original {
        return Err(auth::error(
            409,
            "이모지 원본이 변경되었습니다. 상세 정보를 다시 열어 주세요.",
        ));
    }
    if input.license.is_none() {
        input.license = if row.license.is_some() {
            row.license
        } else {
            cached_license(&mut conn, &key, original)
                .await
                .map_err(db::internal)?
        };
    }
    drop(conn);
    // Download only the stored source, never the URL supplied by the browser.
    super::admin::import_image(input, url).await
}

async fn detail_for(
    conn: &mut AsyncPgConnection,
    host: &str,
    key: &str,
) -> QueryResult<Option<EmojiImport>> {
    let Some(mut row) = row_for(conn, key).await? else {
        return Ok(None);
    };
    let original = legacy_original(conn, host, &row).await?;
    if row.license.is_none() {
        row.license = observed_license(
            conn,
            host,
            key,
            original.as_deref().unwrap_or(&row.icon_url),
            &row,
        )
        .await?;
    }
    let mut draft = import_draft(row);
    if let Some(original) = original {
        draft.url = original;
    }
    Ok(Some(draft))
}

fn missing_source() -> ServerFnError {
    auth::error(404, "알려진 원격 이모지를 찾지 못했습니다.")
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
    known_remote_emojis::table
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
            known_remote_emojis::source_rank,
            known_remote_emojis::source_id,
        ))
        .first(conn)
        .await
        .optional()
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
    clean_host(host).is_some_and(|clean| clean == host) && is_emoji_name(name) && value.len() <= 401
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
            Url::parse(fixture).ok().is_some_and(|origin| {
                origin.scheme() == url.scheme() && origin.origin() == url.origin()
            })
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
mod tests;
