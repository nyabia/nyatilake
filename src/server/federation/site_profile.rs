use super::{db, network, policy};
use crate::models::note::NoteSite;
use crate::server::{
    media,
    remote_cache::{self, SITE_ICON_MAX_BYTES, SITE_ICON_SCOPE},
    schema::{federation_site_profiles, site_settings},
    sql::federation_contact_allowed,
};
use anyhow::ensure;
use chrono::{DateTime, Utc};
use diesel::{
    dsl::{case_when, now, IntervalDsl},
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use url::Url;

const ACTIVE_SITES: i64 = 32;
const ACTIVE_POLL: Duration = Duration::from_secs(60);
const MAX_ICON_CANDIDATES: usize = 4;
const MAX_HOMEPAGE_ICONS: usize = MAX_ICON_CANDIDATES - 1;
const MAX_ICON_SOURCE_BYTES: usize = 2048;

diesel::define_sql_function! {
    fn federation_peer_uri_authority(uri: Nullable<Text>) -> Nullable<Text>;
}

#[derive(Queryable)]
struct SiteRow {
    host: String,
    name: Option<String>,
    source: Option<String>,
    legacy: bool,
    peer_allowed: bool,
    source_allowed: bool,
}

async fn site_rows(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
    include_local: bool,
) -> QueryResult<Vec<SiteRow>> {
    use federation_site_profiles as site;

    let peers = site::table
        .filter(site::host.eq_any(hosts))
        .filter(
            site::name
                .is_not_null()
                .or(site::icon_source.is_not_null())
                .or(site::icon.is_not_null()),
        )
        .select((
            site::host,
            site::name,
            site::icon_source,
            site::icon.is_not_null(),
            federation_contact_allowed(site::host.nullable(), false),
            federation_contact_allowed(federation_peer_uri_authority(site::icon_source), false),
        ));
    if !include_local {
        return peers.load(conn).await;
    }
    let local = site_settings::table
        .filter(site_settings::id)
        .filter(site_settings::name.ne(""))
        .select((
            "".into_sql::<Text>(),
            site_settings::name.nullable(),
            None::<&str>.into_sql::<Nullable<Text>>(),
            false.into_sql::<Bool>(),
            false.into_sql::<Bool>(),
            false.into_sql::<Bool>(),
        ));
    peers.union_all(local).load(conn).await
}

pub(crate) async fn labels(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
) -> QueryResult<HashMap<String, NoteSite>> {
    let rows = site_rows(conn, hosts, true).await?;
    let icons = available_icons(conn, &rows, crate::server::config().federation_enabled).await?;
    Ok(rows
        .into_iter()
        .zip(icons)
        .filter_map(|(row, has_icon)| {
            let name = row.name.or_else(|| has_icon.then(|| row.host.clone()))?;
            Some((row.host, NoteSite { name, has_icon }))
        })
        .collect())
}

pub(in crate::server) async fn cached_icon_hosts(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
) -> QueryResult<HashSet<String>> {
    if hosts.is_empty() || !crate::server::config().federation_enabled {
        return Ok(HashSet::new());
    }
    let rows = site_rows(conn, hosts, false).await?;
    Ok(available_icons(conn, &rows, true)
        .await?
        .into_iter()
        .zip(rows)
        .filter_map(|(available, row)| available.then_some(row.host))
        .collect())
}

async fn available_icons(
    conn: &mut AsyncPgConnection,
    rows: &[SiteRow],
    enabled: bool,
) -> QueryResult<Vec<bool>> {
    let mut available = vec![false; rows.len()];
    let mut candidates = Vec::new();
    if !enabled {
        return Ok(available);
    }
    for (index, row) in rows.iter().enumerate().filter(|(_, row)| row.peer_allowed) {
        if let Some(source) = icon_source(row.source.as_deref()) {
            if !row.source_allowed {
                continue;
            }
            if !row.legacy {
                candidates.push((index, cache_id(&source)));
            }
        }
        available[index] = row.legacy;
    }

    let keys: Vec<_> = candidates.iter().map(|(_, key)| key.as_str()).collect();
    let fresh = remote_cache::fresh_ids(conn, &keys).await?;
    for (index, key) in candidates {
        available[index] = fresh.contains(&key);
    }
    Ok(available)
}

fn icon_source(source: Option<&str>) -> Option<Url> {
    source.and_then(|source| usable_icon_url(Url::parse(source).ok()?))
}

fn cache_id(source: &Url) -> String {
    remote_cache::public_id(SITE_ICON_SCOPE, source.as_str())
}

pub(in crate::server) async fn icon(Path(host): Path<String>, headers: HeaderMap) -> Response {
    let mut response = icon_response(host, headers).await;
    if response.status() == StatusCode::NOT_FOUND {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    response
}

pub(in crate::server) async fn cached_icon(host: Path<String>, headers: HeaderMap) -> Response {
    icon(host, headers).await
}

fn peer_origin(host: &str) -> Option<Url> {
    if host.is_empty() || host.len() > 260 {
        return None;
    }
    let url = Url::parse(&format!("https://{host}")).ok()?;
    (url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.authority().eq_ignore_ascii_case(host))
    .then_some(url)
}

async fn icon_response(host: String, headers: HeaderMap) -> Response {
    if !crate::server::config().federation_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(origin) = peer_origin(&host) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let row = federation_site_profiles::table
        .filter(federation_site_profiles::host.eq(&host))
        .filter(
            federation_site_profiles::icon_source
                .is_not_null()
                .or(federation_site_profiles::icon.is_not_null()),
        )
        .select((
            federation_site_profiles::icon_source,
            federation_site_profiles::icon,
        ))
        .first::<(Option<String>, Option<Vec<u8>>)>(&mut conn)
        .await
        .optional();
    let row = match row {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let source = icon_source(row.0.as_deref());
    if !icon_allowed(&mut conn, &origin, source.as_ref())
        .await
        .unwrap_or(false)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    drop(conn);

    if let Some(url) = source {
        let response =
            remote_cache::respond_public_cached(SITE_ICON_SCOPE, url.as_str(), &headers).await;
        if response.status() != StatusCode::NOT_FOUND || row.1.is_none() {
            return response;
        }
    }
    let Some(icon) = row.1 else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(&icon));
    match remote_cache::get_or_fill(&format!("site-icons/{host}"), &digest, async move {
        Ok(media::Upload::webp(icon, None))
    })
    .await
    {
        Ok(cached) => cached.respond(&headers).await.into_response(),
        Err(status) => status.into_response(),
    }
}

async fn icon_allowed(
    conn: &mut AsyncPgConnection,
    peer: &Url,
    source: Option<&Url>,
) -> QueryResult<bool> {
    diesel::select(federation_contact_allowed(peer.authority(), false).and(
        federation_contact_allowed(source.unwrap_or(peer).authority(), false),
    ))
    .get_result(conn)
    .await
}

async fn vetted_icon_upload(
    client: &ClientWithMiddleware,
    peer: &Url,
    source: &Url,
) -> Result<media::Upload, StatusCode> {
    let upload = fetch_icon(client, source.clone()).await?;
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    match icon_allowed(&mut conn, peer, Some(source)).await {
        Ok(true) => Ok(upload),
        Ok(false) => Err(StatusCode::NOT_FOUND),
        Err(_) => Err(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn fetch_icon(client: &ClientWithMiddleware, url: Url) -> Result<media::Upload, StatusCode> {
    let permit = media::remote_media_permit(Duration::from_secs(12)).await?;
    let bytes = read(client, url, SiteResource::Icon)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    // The icon policy is process_image itself: only a re-encoded still WebP,
    // so an animated container that would pass through process_upload intact
    // is refused here.
    media::process_with_permit(permit, move || {
        media::process_image(&bytes, 64, SITE_ICON_MAX_BYTES)
            .map(|(bytes, w, h)| media::Upload::webp(bytes, Some((w, h))))
            .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)
    })
    .await
}

fn peer_url(base: &Url, path: &str) -> Option<Url> {
    let mut url = base.join(path).ok()?;
    if url.origin() != base.origin() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn advertised_icon(base: &Url, path: &str) -> Option<Url> {
    if path.trim().is_empty() {
        return None;
    }
    usable_icon_url(base.join(path).ok()?)
}

fn usable_icon_url(mut url: Url) -> Option<Url> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let filename = url.path_segments()?.next_back()?;
    let (stem, _) = filename.rsplit_once('.').unwrap_or((filename, ""));
    if stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part.eq_ignore_ascii_case("splash") || part.eq_ignore_ascii_case("placeholder"))
    {
        return None;
    }
    url.set_fragment(None);
    (url.as_str().len() <= MAX_ICON_SOURCE_BYTES).then_some(url)
}

#[derive(Clone, Copy)]
enum SiteResource {
    Homepage,
    Json,
    Icon,
}

fn image_type(kind: &str) -> bool {
    matches!(kind, "image/png" | "image/webp" | "image/jpeg")
}

async fn read(
    client: &ClientWithMiddleware,
    url: Url,
    resource: SiteResource,
) -> anyhow::Result<Vec<u8>> {
    let (accept, limit) = match resource {
        SiteResource::Homepage => ("text/html", 64 * 1024),
        SiteResource::Json => ("application/json,application/manifest+json", 64 * 1024),
        SiteResource::Icon => (
            "image/png,image/webp,image/jpeg",
            network::media::ICON_BYTES,
        ),
    };
    let mut res = client
        .get(url)
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .await?;
    ensure!(res.status().is_success(), "site metadata request failed");
    ensure!(
        matches!(resource, SiteResource::Homepage)
            || res
                .content_length()
                .is_none_or(|length| length <= limit as u64),
        "site metadata too large"
    );

    let kind = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    ensure!(
        match resource {
            SiteResource::Homepage => kind == "text/html",
            SiteResource::Json => matches!(
                kind.as_str(),
                "application/json" | "application/manifest+json" | "application/jrd+json"
            ),
            SiteResource::Icon => image_type(&kind),
        },
        "unexpected site metadata type"
    );

    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        let remaining = limit - bytes.len();
        if matches!(resource, SiteResource::Homepage) && chunk.len() >= remaining {
            bytes.extend_from_slice(&chunk[..remaining]);
            break;
        }
        ensure!(chunk.len() <= remaining, "site metadata too large");
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn name(value: &str) -> Option<String> {
    let name: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(101)
        .collect();
    (!name.is_empty() && name.chars().count() <= 100).then_some(name)
}

async fn node_name(client: &ClientWithMiddleware, base: &Url) -> Option<String> {
    let index: serde_json::Value = serde_json::from_slice(
        &read(
            client,
            base.join("/.well-known/nodeinfo").ok()?,
            SiteResource::Json,
        )
        .await
        .ok()?,
    )
    .ok()?;
    let link = index.get("links")?.as_array()?.iter().find_map(|link| {
        let rel = link.get("rel")?.as_str()?;
        if !matches!(
            rel,
            "http://nodeinfo.diaspora.software/ns/schema/2.0"
                | "http://nodeinfo.diaspora.software/ns/schema/2.1"
        ) {
            return None;
        }
        peer_url(base, link.get("href")?.as_str()?)
    })?;
    let info: serde_json::Value =
        serde_json::from_slice(&read(client, link, SiteResource::Json).await.ok()?).ok()?;
    name(info.pointer("/metadata/nodeName")?.as_str()?)
}

#[derive(Default, Deserialize)]
struct Manifest {
    name: Option<String>,
    short_name: Option<String>,
    #[serde(default)]
    icons: Vec<ManifestIcon>,
}
#[derive(Deserialize)]
struct ManifestIcon {
    src: String,
    #[serde(rename = "type")]
    mime: Option<String>,
}

#[derive(Default)]
struct Homepage {
    title: Option<String>,
    manifest: Option<Url>,
    icons: Vec<Url>,
}

fn homepage_links(page: &Url, bytes: &[u8]) -> Option<Homepage> {
    let dom = html2text::config::plain().parse_html(bytes).ok()?;
    let html = child_element(&dom.document, "html")?;
    let head = child_element(&html, "head")?;
    let elements = head.children.borrow();
    let base = elements
        .iter()
        .filter_map(|element| attributes(element, "base"))
        .find_map(|attr| attr("href"))
        .and_then(|href| page.join(&href).ok());
    let resource_url = |href: &str| base.as_ref().unwrap_or(page).join(href).ok();

    let mut result = Homepage::default();
    for element in elements.iter() {
        if let Some(attr) = attributes(element, "link") {
            let Some(rel) = attr("rel") else { continue };
            let has_rel = |value| {
                rel.split_ascii_whitespace()
                    .any(|part| part.eq_ignore_ascii_case(value))
            };
            if result.manifest.is_none() && has_rel("manifest") {
                result.manifest = attr("href")
                    .as_deref()
                    .and_then(resource_url)
                    .and_then(|url| peer_url(page, url.as_str()));
            }
            if result.icons.len() < MAX_HOMEPAGE_ICONS
                && has_rel("icon")
                && attr("type").as_deref().is_none_or(image_type)
            {
                if let Some(url) = attr("href")
                    .as_deref()
                    .filter(|href| !href.trim().is_empty())
                    .and_then(resource_url)
                    .and_then(|url| advertised_icon(page, url.as_str()))
                {
                    if !result.icons.contains(&url) {
                        result.icons.push(url);
                    }
                }
            }
        }
        if result.title.is_none() {
            if let Some(attr) = attributes(element, "meta") {
                if attr("property").as_deref() == Some("og:site_name") {
                    result.title = attr("content").as_deref().and_then(name);
                }
            }
        }
    }
    Some(result)
}

fn child_element(parent: &html2text::Handle, tag: &str) -> Option<html2text::Handle> {
    parent
        .children
        .borrow()
        .iter()
        .find(|node| matches!(&node.data, html2text::Element { name, .. } if &*name.local == tag && name.ns == html2text::ns!(html)))
        .cloned()
}

fn attributes<'a>(
    node: &'a html2text::Handle,
    tag: &str,
) -> Option<impl Fn(&str) -> Option<String> + 'a> {
    let html2text::Element { name, attrs, .. } = &node.data else {
        return None;
    };
    if &*name.local != tag || name.ns != html2text::ns!(html) {
        return None;
    }
    Some(move |key: &str| {
        attrs
            .borrow()
            .iter()
            .find(|attr| &*attr.name.local == key && attr.name.ns == html2text::ns!())
            .map(|attr| attr.value.to_string())
    })
}

async fn discover(client: &ClientWithMiddleware, base: &Url) -> (Option<String>, Vec<Url>) {
    let homepage = read(client, base.clone(), SiteResource::Homepage)
        .await
        .ok()
        .and_then(|bytes| homepage_links(base, &bytes))
        .unwrap_or_default();
    let mut candidates = homepage.icons;
    let mut manifest_title = None;
    if let Some(url) = homepage.manifest {
        let manifest: Manifest = tokio::time::timeout(
            Duration::from_secs(4),
            read(client, url.clone(), SiteResource::Json),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
        manifest_title = manifest
            .name
            .as_deref()
            .and_then(name)
            .or_else(|| manifest.short_name.as_deref().and_then(name));
        for icon in manifest.icons {
            if candidates.len() == MAX_ICON_CANDIDATES {
                break;
            }
            if icon.mime.as_deref().is_some_and(|mime| !image_type(mime)) {
                continue;
            }
            if let Some(icon) = advertised_icon(&url, &icon.src) {
                if !candidates.contains(&icon) {
                    candidates.push(icon);
                }
            }
        }
    }

    let title = match manifest_title.or(homepage.title) {
        Some(title) => Some(title),
        None => tokio::time::timeout(Duration::from_secs(4), node_name(client, base))
            .await
            .ok()
            .flatten(),
    };
    (title, candidates)
}

#[derive(QueryableByName)]
struct ActiveSite {
    #[diesel(sql_type = Text)]
    host: String,
    #[diesel(sql_type = Text)]
    direction: String,
    #[diesel(sql_type = Timestamptz)]
    last_attempt_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Text>)]
    icon_source: Option<String>,
    #[diesel(sql_type = Bool)]
    eligible: bool,
}

struct TrafficCursor {
    last_attempt_at: DateTime<Utc>,
    host: String,
    direction: String,
}

async fn schedule_active_sites(
    conn: &mut AsyncPgConnection,
    cursor: &mut Option<TrafficCursor>,
) -> QueryResult<usize> {
    use federation_site_profiles as site;

    // Advance over traffic rows even when their profiles are fresh or blocked.
    #[expect(
        clippy::disallowed_methods,
        reason = "Limit indexed traffic before grouping distinct authorities and joining site profiles"
    )]
    let rows = diesel::sql_query(
        "SELECT traffic.authority AS host, traffic.direction, traffic.last_attempt_at,
                CASE WHEN federation_contact_allowed(federation_peer_uri_authority(s.icon_source), false)
                     THEN s.icon_source END AS icon_source,
                (traffic.last_success_at > now() - interval '7 days'
                 AND (s.host IS NULL OR (NOT s.pending
                   AND (s.next_attempt <= now() OR s.next_attempt > now() + interval '1 day')))
                 AND federation_contact_allowed(traffic.authority, false)) IS TRUE AS eligible
         FROM (
             SELECT authority, direction, last_attempt_at, last_success_at
             FROM federation_peer_traffic
             WHERE last_attempt_at > now() - interval '7 days'
               AND last_attempt_at <= COALESCE($1, now())
               AND ($1 IS NULL OR last_attempt_at < $1
                    OR (last_attempt_at = $1 AND (authority, direction) > ($2, $3)))
             ORDER BY last_attempt_at DESC, authority, direction
             LIMIT $4
         ) traffic
         LEFT JOIN federation_site_profiles s ON s.host = traffic.authority
         ORDER BY traffic.last_attempt_at DESC, traffic.authority, traffic.direction",
    )
    .bind::<Nullable<Timestamptz>, _>(cursor.as_ref().map(|c| c.last_attempt_at))
    .bind::<Nullable<Text>, _>(cursor.as_ref().map(|c| c.host.as_str()))
    .bind::<Nullable<Text>, _>(cursor.as_ref().map(|c| c.direction.as_str()))
    .bind::<BigInt, _>(ACTIVE_SITES)
    .load::<ActiveSite>(conn)
    .await?;

    *cursor = if rows.len() == ACTIVE_SITES as usize {
        rows.last().map(|row| TrafficCursor {
            last_attempt_at: row.last_attempt_at,
            host: row.host.clone(),
            direction: row.direction.clone(),
        })
    } else {
        None
    };
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| row.eligible)
        .map(|row| {
            (
                row.host,
                icon_source(row.icon_source.as_deref())
                    .as_ref()
                    .map(cache_id),
            )
        })
        .collect();
    let ids: Vec<_> = rows.iter().filter_map(|(_, id)| id.as_deref()).collect();
    let current = remote_cache::current_site_icon_ids(conn, &ids).await?;
    let mut hosts: Vec<_> = rows
        .iter()
        .filter(|(_, id)| id.as_ref().is_none_or(|id| !current.contains(id)))
        .map(|(host, _)| host.as_str())
        .collect();
    if hosts.is_empty() {
        return Ok(0);
    }
    hosts.sort_unstable();
    hosts.dedup();
    conn.transaction(async |conn| {
        let mut pending = Vec::with_capacity(hosts.len());
        for host in hosts {
            if super::retirement::lock_open(conn, host).await? {
                pending.push(site::host.eq(host));
            }
        }
        if pending.is_empty() {
            return Ok(0);
        }
        let stamp = now.into_sql::<Timestamptz>();
        let schedule = diesel::insert_into(site::table)
            .values(pending)
            .on_conflict(site::host)
            .do_update()
            .set((site::pending.eq(true), site::next_attempt.eq(stamp)));
        diesel::query_dsl::methods::FilterDsl::filter(
            schedule,
            site::pending.eq(false).and(
                site::next_attempt
                    .le(now)
                    .or(site::next_attempt.gt(stamp + 1.days())),
            ),
        )
        .execute(conn)
        .await
    })
    .await
}

async fn claim_site(conn: &mut AsyncPgConnection) -> QueryResult<Option<(String, Option<String>)>> {
    use federation_site_profiles as site;

    let candidate = diesel::alias!(site as site_candidate);
    let due = candidate
        .filter(candidate.field(site::pending))
        .filter(candidate.field(site::next_attempt).le(now))
        .order(candidate.field(site::next_attempt))
        .limit(1)
        .for_update()
        .skip_locked()
        .select(candidate.field(site::host));
    diesel::update(site::table.filter(site::host.eq_any(due)))
        .set((
            site::pending.eq(false),
            site::next_attempt.eq(now.into_sql::<Timestamptz>() + 1.days()),
        ))
        .returning((site::host, site::icon_source))
        .get_result(conn)
        .await
        .optional()
}

async fn next_site(
    client: &ClientWithMiddleware,
    reschedule: bool,
    cursor: &mut Option<TrafficCursor>,
) -> anyhow::Result<bool> {
    use federation_site_profiles as site;

    diesel::define_sql_function! {
        #[sql_name = "coalesce"]
        fn keep_site_text(discovered: Nullable<Text>, previous: Nullable<Text>) -> Nullable<Text>;
    }

    let mut conn = db::connection().await?;
    if reschedule {
        schedule_active_sites(&mut conn, cursor).await?;
    }
    let Some((host, previous)) = claim_site(&mut conn).await? else {
        return Ok(false);
    };
    let mut url = peer_origin(&host).ok_or_else(|| anyhow::anyhow!("invalid site host"))?;
    let fixtures = &crate::server::config().federation_test_origins;
    if !fixtures.is_empty() {
        let fixture = format!("http://{host}");
        if fixtures.contains(&fixture) {
            url = Url::parse(&fixture)?;
        }
    }
    if !policy::allowed(&mut conn, &url, false).await? {
        return Ok(true);
    }
    if let Some(source) = icon_source(previous.as_deref()) {
        let id = cache_id(&source);
        if !remote_cache::current_site_icon_ids(&mut conn, &[&id])
            .await?
            .is_empty()
            && policy::allowed(&mut conn, &source, false).await?
        {
            return Ok(true);
        }
    }
    drop(conn);

    let (name, candidates) = discover(client, &url).await;
    let icon = tokio::time::timeout(Duration::from_secs(35), warm_icon(client, &url, candidates))
        .await
        .ok()
        .transpose()?
        .flatten();
    if name.is_some() || icon.is_some() {
        let mut conn = db::connection().await?;
        // Recording a fresh source retires any pre-cache bytes: the managed
        // cache, not PostgreSQL, holds the image from here on.
        let peer = super::peer::Authority::from_url(&url)
            .ok_or_else(|| anyhow::anyhow!("invalid site authority"))?
            .into_string();
        conn.transaction::<_, diesel::result::Error, _>(async |conn| {
            if super::retirement::lock_open(conn, &peer).await? {
                let keep_bytes = icon.is_none().into_sql::<Bool>();
                diesel::update(site::table.find(&host))
                    .set((
                        site::name.eq(keep_site_text(name, site::name)),
                        site::icon_source.eq(keep_site_text(icon, site::icon_source)),
                        site::icon.eq(case_when(keep_bytes, site::icon)),
                    ))
                    .execute(conn)
                    .await?;
            }
            Ok(())
        })
        .await?;
    }
    Ok(true)
}

async fn warm_icon(
    client: &ClientWithMiddleware,
    peer: &Url,
    candidates: Vec<Url>,
) -> anyhow::Result<Option<String>> {
    for source in candidates {
        let mut conn = db::connection().await?;
        if !icon_allowed(&mut conn, peer, Some(&source)).await? {
            continue;
        }
        drop(conn);
        match remote_cache::refresh_site_icon(
            super::discovery::authority(peer),
            source.as_str(),
            vetted_icon_upload(client, peer, &source),
        )
        .await
        {
            Ok(_) => return Ok(Some(String::from(source))),
            Err(StatusCode::SERVICE_UNAVAILABLE) => break,
            Err(_) => continue,
        }
    }
    Ok(None)
}

pub(super) async fn worker() {
    let Ok(client) = network::client(&crate::server::config().federation_test_origins) else {
        return;
    };
    let mut next_poll = Instant::now();
    let mut cursor = None;
    loop {
        let reschedule = Instant::now() >= next_poll;
        if reschedule {
            next_poll = Instant::now() + ACTIVE_POLL;
        }
        let seconds = match next_site(&client, reschedule, &mut cursor).await {
            Ok(true) => 2,
            Ok(false) => 20,
            Err(error) => {
                tracing::warn!(%error, "site profile worker pass failed");
                20
            }
        };
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{routing::get, Router};

    #[test]
    fn site_icon_route_accepts_only_a_peer_authority() {
        assert!(peer_origin("peer.example").is_some());
        assert!(peer_origin("peer.example:8443").is_some());
        for path in [
            "",
            "peer.example/path",
            "user@peer.example",
            "peer.example?key=value",
            "peer.example%2fother",
        ] {
            assert!(peer_origin(path).is_none(), "{path}");
        }
    }

    #[test]
    fn only_same_origin_without_credentials_supplies_site_assets() {
        let base = Url::parse("https://server.example/manifest.json").unwrap();
        assert_eq!(
            peer_url(&base, "/favicon.png").unwrap().path(),
            "/favicon.png"
        );
        for url in [
            "//other.example/icon.png",
            "https://test@server.example/icon",
            "http://server.example/f",
            "data:image/png,0",
        ] {
            assert!(peer_url(&base, url).is_none());
        }
        assert!(name(&"나".repeat(101)).is_none());
    }
    #[tokio::test]
    async fn prefers_advertised_favicon_to_manifest_artwork() {
        use dioxus::server::axum::response::Html;
        use std::sync::{Arc, Mutex};

        let paths = Arc::new(Mutex::new(Vec::new()));
        let requests = paths.clone();

        let app = Router::new()
            .route("/", get(|| async {
                Html(r#"<head><base href="/branding/"><link href="release-2.webmanifest" rel=MANIFEST>
                    <link rel="shortcut icon" href="badge.png"><meta property="og:site_name" content="Fallback"></head>"#)
            }))
            .route("/branding/release-2.webmanifest", get(|| async {
                ([(header::CONTENT_TYPE, "application/manifest+json")],
                    r#"{"name":"자체 이름","icons":[{"src":"/static-assets/splash.png","sizes":"300x300","type":"image/png","purpose":"any"},{"src":"//never-fetch.example/logo.png","sizes":"192x192","type":"image/png","purpose":"maskable"},{"src":"/icons/site-placeholder.webp","type":"image/webp"}]}"#)
            }))
            .route("/branding/badge.png", get(|| async { StatusCode::IM_A_TEAPOT }))
            .fallback(|| async { StatusCode::NOT_FOUND })
            .layer(dioxus::server::axum::middleware::from_fn(
                move |request: dioxus::server::axum::extract::Request, next: dioxus::server::axum::middleware::Next| {
                    let requests = requests.clone();
                    async move {
                        requests.lock().unwrap().push(request.uri().path().to_owned());
                        next.run(request).await
                    }
                },
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let base = Url::parse(&origin).unwrap();
        let advertised = base.join("/branding/badge.png").unwrap();
        let client = network::transport_test_client(&[origin]).unwrap();
        let server = tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await });
        let (title, candidates) = discover(&client, &base).await;
        server.abort();

        assert_eq!(title.as_deref(), Some("자체 이름"));
        assert_eq!(
            candidates,
            [
                advertised,
                Url::parse("http://never-fetch.example/logo.png").unwrap(),
            ]
        );
        // Discovery only reads metadata. Icon fills use the vetted network
        // client, independently checking each candidate destination.
        assert_eq!(
            *paths.lock().unwrap(),
            ["/", "/branding/release-2.webmanifest"]
        );
    }

    #[tokio::test]
    async fn site_icon_fill_re_encodes_stills_and_refuses_animation() {
        use clap::Parser;
        use image::{codecs::gif::GifEncoder, Frame, RgbaImage};
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));

        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 8)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let still = cursor.into_inner();
        let mut animated = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut animated);
            for color in [0, 255] {
                let frame = RgbaImage::from_pixel(8, 8, image::Rgba([color, 0, 0, 255]));
                encoder.encode_frame(Frame::new(frame)).unwrap();
            }
        }

        let app = Router::new()
            .route("/still.png", {
                let body = still;
                get(move || {
                    let body = body.clone();
                    async move { ([(header::CONTENT_TYPE, "image/png")], body) }
                })
            })
            .route("/animated.gif", {
                let body = animated;
                get(move || {
                    let body = body.clone();
                    async move { ([(header::CONTENT_TYPE, "image/png")], body) }
                })
            });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = network::transport_test_client(std::slice::from_ref(&origin)).unwrap();
        let server = tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await });

        let upload = fetch_icon(&client, Url::parse(&format!("{origin}/still.png")).unwrap())
            .await
            .unwrap();
        assert_eq!(upload.mime, "image/webp");
        assert_eq!(
            image::guess_format(&upload.bytes).unwrap(),
            image::ImageFormat::WebP
        );
        // process_image is the policy, so an animated container never reaches
        // the cache even though its type header was an accepted image.
        assert!(matches!(
            fetch_icon(
                &client,
                Url::parse(&format!("{origin}/animated.gif")).unwrap()
            )
            .await,
            Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        ));
        server.abort();
    }

    #[tokio::test]
    #[ignore = "requires a fresh isolated NYATILAKE_TEST_DATABASE_URL and isolated S3_*; run alone, with and without S3_PUBLIC_BASE_URL"]
    async fn site_icon_worker_repairs_active_cache_without_a_read() {
        use crate::server::schema::{federation_domain_rules, remote_cache as cache};
        use clap::Parser;
        use dioxus::server::axum::{body::to_bytes, response::Html};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let mut state = 0x1234_5678_u32;
        let image = image::RgbaImage::from_fn(512, 512, |_, _| {
            let mut channel = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            };
            image::Rgba([channel(), channel(), channel(), 255])
        });
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let png = cursor.into_inner();
        assert!(png.len() > 512 * 1024);
        let (expected, _, _) = media::process_image(&png, 64, SITE_ICON_MAX_BYTES).unwrap();

        let requests = Arc::new(AtomicUsize::new(0));
        let traffic = requests.clone();
        let app = Router::new()
            .route("/", get(|| async {
                Html(r#"<head><meta property="og:site_name" content="Active"><link rel="icon" href="/missing.png"><link rel="icon" href="/new.png"></head>"#)
            }))
            .route("/new.png", get(move || {
                let png = png.clone();
                async move { ([(header::CONTENT_TYPE, "image/png")], png) }
            }))
            .fallback(|| async { StatusCode::NOT_FOUND })
            .layer(dioxus::server::axum::middleware::from_fn(
                move |request: dioxus::server::axum::extract::Request, next: dioxus::server::axum::middleware::Next| {
                    traffic.fetch_add(1, Ordering::Relaxed);
                    async move { next.run(request).await }
                },
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

        let host = listener.local_addr().unwrap().to_string();
        let origin = format!("http://{host}");
        let old_source = Url::parse(&format!("{origin}/old.png")).unwrap();
        let new_source = Url::parse(&format!("{origin}/new.png")).unwrap();
        let server = tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await });

        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let config = crate::server::config::Config::parse_from([
            "test",
            "--database-url",
            &database,
            "--federation-enabled",
            "--federation-test-origins",
            &origin,
        ]);
        let client = network::client(&config.federation_test_origins).unwrap();
        assert!(crate::server::CONFIG.set(config).is_ok());
        db::migrate(database.clone(), None).await.unwrap();
        db::init_pool(&database, 4).await.unwrap();
        media::initialize().await.unwrap();

        use federation_site_profiles as site;

        let cold = "inactive-site.example";
        let legacy = "legacy-site.example";
        let mut conn = db::connection().await.unwrap();
        let stamp = now.into_sql::<Timestamptz>();
        for (peer, name, source, bytes, due) in [
            (host.as_str(), "Active", Some(old_source.as_str()), None, 4),
            (cold, "Inactive", Some(old_source.as_str()), None, -8),
            (legacy, "Legacy", None, Some(expected.as_slice()), -8),
        ] {
            diesel::insert_into(site::table)
                .values((
                    site::host.eq(peer),
                    site::name.eq(name),
                    site::icon_source.eq(source),
                    site::icon.eq(bytes),
                    site::pending.eq(false),
                    site::next_attempt.eq(stamp + due.days()),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        diesel::insert_into(cache::table)
            .values((
                cache::id.eq(cache_id(&old_source)),
                cache::storage_key.eq("remote-cache/public/expired-fixture"),
                cache::mime.eq("image/webp"),
                cache::size_bytes.eq(1_i64),
                cache::refresh_after.eq(stamp - 1.days()),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        record_success(&mut conn, &host).await;

        drop(conn);

        let mut cursor = None;
        assert!(next_site(&client, true, &mut cursor).await.unwrap());
        assert!(!next_site(&client, true, &mut cursor).await.unwrap());
        let mut conn = db::connection().await.unwrap();
        let hosts = [host.as_str(), cold, legacy];
        let labels_after = labels(&mut conn, &hosts).await.unwrap();
        assert!(labels_after[host.as_str()].has_icon);
        assert!(!labels_after[cold].has_icon);
        assert!(labels_after[legacy].has_icon);

        assert_eq!(
            site::table
                .find(&host)
                .select(site::icon_source)
                .first::<Option<String>>(&mut conn)
                .await
                .unwrap()
                .as_deref(),
            Some(new_source.as_str())
        );
        assert_eq!(
            cached_icon_hosts(&mut conn, &hosts).await.unwrap(),
            HashSet::from([host.clone(), legacy.to_owned()])
        );
        let request_count = || requests.as_ref().load(Ordering::Relaxed);
        let warmed_requests = request_count();
        assert_eq!(warmed_requests, 3);

        diesel::update(site::table.find(&host))
            .set((
                site::pending.eq(true),
                site::next_attempt.eq(stamp - 1.hours()),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(next_site(&client, false, &mut cursor).await.unwrap());
        assert_eq!(
            request_count(),
            warmed_requests,
            "a fresh 30-day icon must not be fetched again"
        );
        diesel::update(site::table.find(&host))
            .set(site::next_attempt.eq(stamp - 1.hours()))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(!next_site(&client, true, &mut cursor).await.unwrap());
        assert_eq!(request_count(), warmed_requests);

        let missed = cached_icon(Path(cold.to_owned()), HeaderMap::new()).await;
        assert_eq!(missed.status(), StatusCode::NOT_FOUND);
        assert_eq!(missed.headers()[header::CACHE_CONTROL], "private, no-store");
        let direct = crate::server::config().uses_public_media();
        for (site, managed) in [(host.as_str(), true), (legacy, false)] {
            let response = icon(Path(site.to_owned()), HeaderMap::new()).await;
            if direct {
                assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
                let location = response.headers()[header::LOCATION].to_str().unwrap();
                assert!(location.contains("/remote-cache/public/"));
                assert_eq!(
                    location.contains("/remote-cache/public/site-icons/"),
                    managed
                );
                assert_eq!(
                    reqwest::get(location)
                        .await
                        .unwrap()
                        .error_for_status()
                        .unwrap()
                        .bytes()
                        .await
                        .unwrap()
                        .as_ref(),
                    expected
                );
            } else {
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
                assert_eq!(
                    to_bytes(response.into_body(), SITE_ICON_MAX_BYTES)
                        .await
                        .unwrap()
                        .as_ref(),
                    expected
                );
            }
        }
        assert_eq!(request_count(), warmed_requests);

        diesel::update(site::table.find(&host))
            .set(site::next_attempt.eq(stamp + 12.hours()))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(cache::table.find(cache_id(&new_source)))
            .set(cache::refresh_after.eq(stamp + 12.hours()))
            .execute(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            icon_response(host.clone(), HeaderMap::new()).await.status(),
            if direct {
                StatusCode::TEMPORARY_REDIRECT
            } else {
                StatusCode::OK
            }
        );
        assert!(
            !next_site(&client, true, &mut cursor).await.unwrap(),
            "an unexpired retry cooldown must hold"
        );
        diesel::update(site::table.find(&host))
            .set(site::next_attempt.eq(stamp - 1.hours()))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(next_site(&client, true, &mut cursor).await.unwrap());
        assert_eq!(request_count(), warmed_requests + 3);

        diesel::insert_into(federation_domain_rules::table)
            .values((
                federation_domain_rules::host.eq(&host),
                federation_domain_rules::rule.eq("blocked"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(!labels(&mut conn, &hosts).await.unwrap()[host.as_str()].has_icon);
        assert_eq!(
            icon_response(host, HeaderMap::new()).await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(request_count(), warmed_requests + 3);

        let unprofiled = "known-active-site.example";
        record_success(&mut conn, unprofiled).await;
        assert_eq!(
            schedule_active_sites(&mut conn, &mut cursor).await.unwrap(),
            1
        );
        assert_eq!(
            claim_site(&mut conn).await.unwrap(),
            Some((unprofiled.to_owned(), None))
        );

        for index in 0..40 {
            let peer = format!("batch-{index:02}.example");
            record_success(&mut conn, &peer).await;
        }
        cursor = None;
        schedule_active_sites(&mut conn, &mut cursor).await.unwrap();
        schedule_active_sites(&mut conn, &mut cursor).await.unwrap();
        let scheduled: i64 = site::table
            .filter(site::host.like("batch-%.example"))
            .filter(site::pending)
            .count()
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(scheduled, 40, "later traffic pages must also be scheduled");
        server.abort();
    }

    async fn record_success(conn: &mut AsyncPgConnection, host: &str) {
        #[expect(
            clippy::disallowed_methods,
            reason = "Seed one already-observed peer without dispatching federation traffic"
        )]
        diesel::sql_query("SELECT federation_peer_sent($1, 'success', 200, 0)")
            .bind::<Text, _>(host)
            .execute(conn)
            .await
            .unwrap();
    }

    #[test]
    fn accepts_public_cdn_icons_but_not_credentials_or_non_http_urls() {
        let page = Url::parse("https://server.example/").unwrap();
        let homepage = homepage_links(
            &page,
            br#"<head>
            <link rel="icon" href="https://cdn.example/site.png#fragment">
            <link rel="manifest" href="https://cdn.example/site.json">
            </head>"#,
        )
        .unwrap();
        assert_eq!(homepage.icons[0].as_str(), "https://cdn.example/site.png");
        assert!(homepage.manifest.is_none());
        for url in [
            "https://user@cdn.example/icon.png",
            "data:image/png,abc",
            "file:///icon.png",
        ] {
            assert!(advertised_icon(&page, url).is_none(), "{url}");
        }
    }

    #[test]
    fn ignores_untrusted_and_inactive_homepage_links() {
        let page = Url::parse("https://server.example").unwrap();
        let homepage = homepage_links(&page, br#"<head>
            <base href="https://different.example/">
            <link rel="manifest" href="webmanifest.json">
            <link rel="icon" href="https://user@server.example/badge.png">
            <script>const html = '<link rel="manifest" href="https://server.example/fake">';</script>
            <meta property="og:site_name" content="A &amp; B">
            </head><body><link rel="manifest" href="https://server.example/body"></body>"#).unwrap();
        assert_eq!(homepage.title.as_deref(), Some("A & B"));
        assert!(homepage.manifest.is_none());
        assert!(homepage.icons.is_empty());
    }
}
