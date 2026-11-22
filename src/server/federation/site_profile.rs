use super::{db, network};
use crate::models::NoteSite;
use anyhow::{ensure, Context};
use diesel::{
    prelude::*,
    sql_types::{Array, Binary, Bool, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};
use url::Url;

pub(crate) async fn labels(
    conn: &mut AsyncPgConnection,
    hosts: &[&str],
) -> QueryResult<HashMap<String, NoteSite>> {
    #[derive(QueryableByName)]
    struct Label {
        #[diesel(sql_type = Text)]
        host: String,
        #[diesel(sql_type = Text)]
        name: String,
        #[diesel(sql_type = Bool)]
        has_icon: bool,
    }
    let rows = diesel::sql_query(
        "SELECT host, coalesce(name, host) name, icon IS NOT NULL AS has_icon
        FROM federation_site_profiles WHERE host=ANY($1) AND (name IS NOT NULL OR icon IS NOT NULL)
        UNION ALL SELECT '', name, false FROM site_settings WHERE id AND name<>''",
    )
    .bind::<Array<Text>, _>(hosts)
    .load::<Label>(conn)
    .await?;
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

pub(crate) async fn icon(Path(host): Path<String>) -> Response {
    #[derive(QueryableByName)]
    struct Icon {
        #[diesel(sql_type = Binary)]
        icon: Vec<u8>,
    }
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match diesel::sql_query(
        "SELECT icon FROM federation_site_profiles WHERE host=$1 AND icon IS NOT NULL",
    )
    .bind::<Text, _>(host)
    .get_result::<Icon>(&mut conn)
    .await
    .optional()
    {
        Ok(Some(icon)) => (
            [
                (header::CONTENT_TYPE, "image/webp"),
                (header::CACHE_CONTROL, "public, max-age=3600"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            icon.icon,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn peer_url(base: &Url, path: &str) -> Option<Url> {
    let mut url = base.join(path).ok()?;
    if url.origin() != base.origin() || !url.username().is_empty() || url.password().is_some() {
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
    let resource_url = |href: &str| {
        let url = base.as_ref().unwrap_or(page).join(href).ok()?;
        peer_url(page, url.as_str())
    };

    let mut result = Homepage::default();
    for element in elements.iter() {
        if let Some(attr) = attributes(element, "link") {
            let Some(rel) = attr("rel") else { continue };
            let has_rel = |value| {
                rel.split_ascii_whitespace()
                    .any(|part| part.eq_ignore_ascii_case(value))
            };
            if result.manifest.is_none() && has_rel("manifest") {
                result.manifest = attr("href").as_deref().and_then(resource_url);
            }
            if result.icon.is_none()
                && has_rel("icon")
                && attr("type").as_deref().is_none_or(image_type)
            {
                result.icon = attr("href").as_deref().and_then(resource_url);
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
) -> anyhow::Result<(Option<String>, Option<Vec<u8>>)> {
    let homepage = read(client, base.clone(), SiteResource::Homepage)
        .await
        .ok()
        .and_then(|bytes| homepage_links(base, &bytes))
        .unwrap_or_default();
    let (manifest_title, manifest_icon) = match homepage.manifest {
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
                .find_map(|icon| peer_url(&url, &icon.src));
            (title, icon)
        }
        None => (None, None),
    };

    let title = match manifest_title.or(homepage.title) {
        Some(title) => Some(title),
        None => node_name(client, base).await,
    };
    let mut icon = None;
    for url in [
        manifest_icon.as_ref(),
        homepage
            .icon
            .as_ref()
            .filter(|url| Some(*url) != manifest_icon.as_ref()),
    ]
    .into_iter()
    .flatten()
    {
        let Ok(bytes) = read(client, url.clone(), SiteResource::Icon).await else {
            continue;
        };
        icon = tokio::task::spawn_blocking(move || {
            crate::server::media::process_image(&bytes, 64, 32768)
                .ok()
                .map(|v| v.0)
        })
        .await?;
        if icon.is_some() {
            break;
        }
    }
    Ok((title, icon))
}

async fn next_site(client: &ClientWithMiddleware) -> anyhow::Result<bool> {
    #[derive(QueryableByName)]
    struct Job {
        #[diesel(sql_type=Text)]
        host: String,
    }
    let mut conn = db::connection().await?;
    let job=diesel::sql_query("UPDATE federation_site_profiles SET pending=false, next_attempt=now()+interval '1 day'
        WHERE host=(SELECT host FROM federation_site_profiles WHERE pending AND next_attempt<=now() ORDER BY next_attempt LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING host")
        .get_result::<Job>(&mut conn).await.optional()?;
    drop(conn);

    let Some(job) = job else { return Ok(false) };
    let fixtures = &crate::server::config().federation_test_origins;
    let base = if fixtures.contains(&format!("http://{}", job.host)) {
        format!("http://{}", job.host)
    } else {
        format!("https://{}", job.host)
    };
    let url = Url::parse(&base)?;
    ensure!(
        url.authority().eq_ignore_ascii_case(&job.host)
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid site host"
    );
    let (name, icon) = tokio::time::timeout(Duration::from_secs(12), discover(client, &url))
        .await
        .context("site metadata timeout")??;
    if name.is_some() || icon.is_some() {
        let mut conn = db::connection().await?;
        diesel::sql_query("UPDATE federation_site_profiles SET name=coalesce($2,name), icon=coalesce($3,icon), next_attempt=now()+interval '7 days' WHERE host=$1")
            .bind::<Text,_>(job.host).bind::<Nullable<Text>,_>(name).bind::<Nullable<Binary>,_>(icon).execute(&mut conn).await?;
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
        use dioxus::server::axum::{response::Html, routing::get, Router};
        use std::sync::{Arc, Mutex};

        let paths = Arc::new(Mutex::new(Vec::new()));
        let requests = paths.clone();
        let mut icon = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 8)
            .write_to(&mut icon, image::ImageFormat::Png)
            .unwrap();
        let icon = icon.into_inner();

        let app = Router::new()
            .route("/", get(|| async {
                Html(r#"<head><base href="/branding/"><link href="release-2.webmanifest" rel=MANIFEST>
                    <link rel="shortcut icon" href="badge.png"><meta property="og:site_name" content="Fallback"></head>"#)
            }))
            .route("/branding/release-2.webmanifest", get(|| async {
                ([(header::CONTENT_TYPE, "application/manifest+json")],
                    r#"{"name":"자체 이름","icons":[{"src":"//never-fetch.example/logo.png"}]}"#)
            }))
            .route("/branding/badge.png", get(move || async move {
                ([(header::CONTENT_TYPE, "image/png")], icon)
            }))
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
        let client = network::transport_test_client(&[origin]).unwrap();
        let server = tokio::spawn(async move { dioxus::server::axum::serve(listener, app).await });
        let (title, icon) = discover(&client, &base).await.unwrap();
        server.abort();

        assert_eq!(title.as_deref(), Some("자체 이름"));
        assert_eq!(
            image::guess_format(&icon.unwrap()).unwrap(),
            image::ImageFormat::WebP
        );
        assert_eq!(
            *paths.lock().unwrap(),
            [
                "/",
                "/branding/release-2.webmanifest",
                "/branding/badge.png"
            ]
        );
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
