use super::{db, network, policy};
use crate::models::note::NoteSite;
use crate::server::{
    media, remote_cache,
    schema::{federation_site_profiles, site_settings},
    sql::coalesce_text,
};
use anyhow::{ensure, Context};
use diesel::{
    dsl::{case_when, now, IntervalDsl},
    prelude::*,
    sql_types::{Bool, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    time::Duration,
};
use url::Url;

pub(crate) async fn labels(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
) -> QueryResult<HashMap<String, NoteSite>> {
    use federation_site_profiles as site;

    #[derive(Queryable)]
    struct Label {
        host: String,
        name: String,
        has_icon: bool,
    }
    let has_icon = site::icon.is_not_null().or(site::icon_source.is_not_null());
    let peers = site::table
        .filter(site::host.eq_any(hosts))
        .filter(site::name.is_not_null().or(has_icon))
        .select((site::host, coalesce_text(site::name, site::host), has_icon));
    let local = site_settings::table
        .filter(site_settings::id)
        .filter(site_settings::name.ne(""))
        .select((
            "".into_sql::<Text>(),
            site_settings::name,
            false.into_sql::<Bool>(),
        ));
    let rows = peers.union_all(local).load::<Label>(conn).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.host,
                NoteSite {
                    name: r.name,
                    has_icon: r.has_icon,
                },
            )
        })
        .collect())
}

pub(in crate::server) async fn cached_icon_hosts(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
) -> QueryResult<HashSet<String>> {
    use federation_site_profiles as site;
    let mut available = HashSet::new();
    if hosts.is_empty() || !crate::server::config().federation_enabled {
        return Ok(available);
    }
    let has_legacy = site::icon.is_not_null();
    let rows = site::table
        .filter(site::host.eq_any(hosts))
        .filter(site::icon_source.is_not_null().or(has_legacy))
        .select((site::host, site::icon_source, has_legacy))
        .load::<(String, Option<String>, bool)>(conn)
        .await?;

    let mut candidates = Vec::new();
    for (host, source, legacy) in rows {
        if let Some(source) = icon_source(source.as_deref()) {
            candidates.push((host, remote_cache::public_id("site-icons", source.as_str())));
        } else if legacy {
            available.insert(host);
        }
    }
    let keys: Vec<_> = candidates.iter().map(|(_, key)| key.as_str()).collect();
    let fresh = remote_cache::fresh_ids(conn, &keys).await?;
    available.extend(
        candidates
            .into_iter()
            .filter_map(|(host, key)| fresh.contains(&key).then_some(host)),
    );
    Ok(available)
}

fn icon_source(source: Option<&str>) -> Option<Url> {
    source
        .and_then(|source| Url::parse(source).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

async fn fill_response(
    scope: &str,
    source: &str,
    headers: &HeaderMap,
    fill: impl Future<Output = Result<media::Upload, StatusCode>>,
) -> Response {
    match remote_cache::get_or_fill(scope, source, remote_cache::Visibility::Public, fill).await {
        Ok(cached) => cached.respond(headers).await.into_response(),
        Err(status) => status.into_response(),
    }
}

pub(in crate::server) async fn icon(Path(host): Path<String>, headers: HeaderMap) -> Response {
    icon_response(host, headers).await
}

pub(in crate::server) async fn cached_icon(
    Path(host): Path<String>,
    headers: HeaderMap,
) -> Response {
    icon_response(host, headers).await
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
    // A cached copy can outlive a moderation change, so the peer source is
    // vetted on cache hits as well as on fills.
    let source = icon_source(row.0.as_deref());
    let mut vetted = policy::allowed(&mut conn, &origin, false)
        .await
        .unwrap_or(false);
    if let Some(url) = &source {
        vetted = vetted
            && policy::allowed(&mut conn, url, false)
                .await
                .unwrap_or(false);
    }
    drop(conn);
    if !vetted {
        return StatusCode::NOT_FOUND.into_response();
    }
    match (source, row.1) {
        (Some(url), _) => {
            remote_cache::respond_public_cached("site-icons", url.as_str(), &headers).await
        }
        (None, Some(icon)) => {
            // Rows written before the icon cache keep serving from a lazy
            // fill of their exact bytes, keyed per host by content digest so
            // a replaced row gets a fresh entry.
            let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(&icon));
            fill_response(
                &format!("site-icons/{host}"),
                &digest,
                &headers,
                async move { Ok(media::Upload::webp(icon, None)) },
            )
            .await
        }
        (None, None) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Download and sanitize one site icon, building the vetted federation
/// client only once the cache proves a fill is needed.
async fn fill_icon(url: &Url) -> Result<media::Upload, StatusCode> {
    let client = network::client(&crate::server::config().federation_test_origins)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    fetch_icon(&client, url.clone()).await
}

async fn fetch_icon(client: &ClientWithMiddleware, url: Url) -> Result<media::Upload, StatusCode> {
    let bytes = read(client, url, SiteResource::Icon)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    // The icon policy is process_image itself: only a re-encoded still WebP,
    // so an animated container that would pass through process_upload intact
    // is refused here.
    tokio::task::spawn_blocking(move || {
        media::process_image(&bytes, 64, 32768)
            .map(|(bytes, w, h)| media::Upload::webp(bytes, Some((w, h))))
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)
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
    let mut url = base.join(path).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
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
        SiteResource::Icon => ("image/png,image/webp,image/jpeg", 512 * 1024),
    };
    let mut res = client
        .get(url)
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .await?;
    ensure!(res.status().is_success(), "site metadata request failed");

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
    icon: Option<Url>,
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
            if result.icon.is_none()
                && has_rel("icon")
                && attr("type").as_deref().is_none_or(image_type)
            {
                result.icon = attr("href")
                    .as_deref()
                    .and_then(resource_url)
                    .and_then(|url| advertised_icon(page, url.as_str()));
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

async fn discover(
    client: &ClientWithMiddleware,
    base: &Url,
) -> anyhow::Result<(Option<String>, Vec<Url>)> {
    let homepage = read(client, base.clone(), SiteResource::Homepage)
        .await
        .ok()
        .and_then(|bytes| homepage_links(base, &bytes))
        .unwrap_or_default();
    let (manifest_title, mut candidates) = match homepage.manifest {
        Some(url) => {
            let manifest: Manifest = read(client, url.clone(), SiteResource::Json)
                .await
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            let title = manifest
                .name
                .as_deref()
                .and_then(name)
                .or_else(|| manifest.short_name.as_deref().and_then(name));
            let icon = manifest
                .icons
                .iter()
                .filter(|icon| icon.mime.as_deref().is_none_or(image_type))
                .find_map(|icon| advertised_icon(&url, &icon.src));
            (title, icon.into_iter().collect::<Vec<_>>())
        }
        None => (None, Vec::new()),
    };

    let title = match manifest_title.or(homepage.title) {
        Some(title) => Some(title),
        None => node_name(client, base).await,
    };
    if let Some(url) = homepage.icon.filter(|url| !candidates.contains(url)) {
        candidates.push(url);
    }
    Ok((title, candidates))
}

async fn next_site(client: &ClientWithMiddleware) -> anyhow::Result<bool> {
    use federation_site_profiles as site;

    diesel::define_sql_function! {
        #[sql_name = "coalesce"]
        fn keep_site_text(discovered: Nullable<Text>, previous: Nullable<Text>) -> Nullable<diesel::sql_types::Text>;
    }

    let mut conn = db::connection().await?;
    let candidate = diesel::alias!(site as site_candidate);
    let due = candidate
        .filter(candidate.field(site::pending))
        .filter(candidate.field(site::next_attempt).le(now))
        .order(candidate.field(site::next_attempt))
        .limit(1)
        .for_update()
        .skip_locked()
        .select(candidate.field(site::host));
    let job = diesel::update(site::table.filter(site::host.eq_any(due)))
        .set((
            site::pending.eq(false),
            site::next_attempt.eq(now.into_sql::<Timestamptz>() + 1.days()),
        ))
        .returning(site::host)
        .get_result::<String>(&mut conn)
        .await
        .optional()?;
    drop(conn);

    let Some(host) = job else { return Ok(false) };
    let fixtures = &crate::server::config().federation_test_origins;
    let base = if fixtures.contains(&format!("http://{host}")) {
        format!("http://{host}")
    } else {
        format!("https://{host}")
    };
    let url = Url::parse(&base)?;
    ensure!(
        url.authority().eq_ignore_ascii_case(&host)
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid site host"
    );
    let (name, candidates) = tokio::time::timeout(Duration::from_secs(12), discover(client, &url))
        .await
        .context("site metadata timeout")??;
    // Discovery primes the managed cache with the first advertised icon that
    // fills, so the first view is a hit and a candidate that cannot fill or
    // sanitize falls back to the next one.
    let mut icon = None;
    for candidate in candidates {
        if candidate.as_str().len() > 2048 {
            continue;
        }
        if remote_cache::get_or_fill(
            "site-icons",
            candidate.as_str(),
            remote_cache::Visibility::Public,
            fill_icon(&candidate),
        )
        .await
        .is_ok()
        {
            icon = Some(String::from(candidate));
            break;
        }
    }
    if name.is_some() || icon.is_some() {
        let mut conn = db::connection().await?;
        // Recording a fresh source retires any pre-cache bytes: the managed
        // cache, not PostgreSQL, holds the image from here on.
        let keep_bytes = icon.is_none().into_sql::<Bool>();
        diesel::update(site::table.find(&host))
            .set((
                site::name.eq(keep_site_text(name, site::name)),
                site::icon_source.eq(keep_site_text(icon, site::icon_source)),
                site::icon.eq(case_when(keep_bytes, site::icon)),
                site::next_attempt.eq(now.into_sql::<Timestamptz>() + 7.days()),
            ))
            .execute(&mut conn)
            .await?;
    }
    Ok(true)
}

pub(super) async fn worker() {
    let Ok(client) = network::client(&crate::server::config().federation_test_origins) else {
        return;
    };
    loop {
        let seconds = if next_site(&client).await.unwrap_or(false) {
            2
        } else {
            20
        };
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{http::header, routing::get, Router};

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
    async fn discovers_site_metadata_from_advertised_paths() {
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
                    r#"{"name":"자체 이름","icons":[{"src":"//never-fetch.example/logo.png","sizes":"192x192","type":"image/png","purpose":"maskable"},{"src":"/static-assets/splash.png","sizes":"300x300","type":"image/png","purpose":"any"}]}"#)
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
        let (title, candidates) = discover(&client, &base).await.unwrap();
        server.abort();

        assert_eq!(title.as_deref(), Some("자체 이름"));
        assert_eq!(
            candidates,
            [
                Url::parse("http://never-fetch.example/logo.png").unwrap(),
                advertised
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
        use image::{codecs::gif::GifEncoder, Frame, RgbaImage};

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
        assert_eq!(
            homepage.icon.unwrap().as_str(),
            "https://cdn.example/site.png"
        );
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
        assert!(homepage.icon.is_none());
    }
}
