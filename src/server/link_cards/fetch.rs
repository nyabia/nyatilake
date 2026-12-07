use super::{limits, safe_url};
use crate::server::{federation::network, media};
use reqwest::header;
use reqwest_middleware::ClientWithMiddleware;
use scraper::{Html, Selector};
use std::{sync::LazyLock, time::Duration};
use url::Url;

pub(super) struct Metadata {
    pub title: String,
    pub description: String,
    pub thumbnail: Option<Vec<u8>>,
}

pub(super) async fn fetch(url: &Url) -> Option<Metadata> {
    let fixtures = &super::destinations().fixtures;
    let client = network::client(fixtures).ok()?;
    tokio::time::timeout(Duration::from_secs(15), fetch_with(&client, url))
        .await
        .ok()?
}

async fn fetch_with(client: &ClientWithMiddleware, url: &Url) -> Option<Metadata> {
    let html = download(client, url, &["text/html"], limits::HTML).await?;
    let (title, description, image) = head(std::str::from_utf8(&html).ok()?)?;
    let thumbnail = if let Some(link) = image
        .and_then(|s| url.join(&s).ok())
        .filter(|link| link.origin() == url.origin() && safe_url(link.as_str()).is_some())
    {
        if let Some(bytes) = download(
            client,
            &link,
            &["image/png", "image/jpeg", "image/webp"],
            limits::IMAGE,
        )
        .await
        {
            tokio::task::spawn_blocking(move || normalize(&bytes))
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };
    Some(Metadata {
        title,
        description,
        thumbnail,
    })
}

fn normalize(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = media::decode_still_image(bytes).ok()?;
    let side = image.width().min(image.height());
    let central = image.crop_imm(
        (image.width() - side) / 2,
        (image.height() - side) / 2,
        side,
        side,
    );
    let thumb = central.thumbnail_exact(80, 80).to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 78)
        .encode_image(&thumb)
        .ok()?;
    (jpeg.len() <= limits::THUMB).then_some(jpeg)
}

async fn download(
    client: &ClientWithMiddleware,
    url: &Url,
    types: &[&str],
    limit: usize,
) -> Option<Vec<u8>> {
    let mut response = client
        .get(url.clone())
        .header(header::ACCEPT, types.join(", "))
        .send()
        .await
        .ok()?;
    let headers = response.headers();
    if response.status() != reqwest::StatusCode::OK
        || headers.contains_key(header::WWW_AUTHENTICATE)
        || headers.contains_key(header::CONTENT_ENCODING)
        || headers.contains_key(header::CONTENT_RANGE)
        || headers.get_all(header::CACHE_CONTROL).iter().any(|v| {
            v.to_str().map_or(true, |s| {
                s.split(',').any(|d| {
                    matches!(
                        d.split('=')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase()
                            .as_str(),
                        "private" | "no-store"
                    )
                })
            })
        })
        || headers
            .get_all("x-robots-tag")
            .iter()
            .any(|v| v.to_str().map_or(true, restricted))
    {
        return None;
    }
    let kind = headers
        .get(header::CONTENT_TYPE)?
        .to_str()
        .ok()?
        .split(';')
        .next()?
        .trim();
    if !types.iter().any(|t| t.eq_ignore_ascii_case(kind))
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return None;
    }
    let mut out = Vec::with_capacity(response.content_length().unwrap_or(0).min(16_384) as usize);
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - out.len() {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

fn restricted(s: &str) -> bool {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .any(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "none" | "noindex" | "nosnippet" | "noarchive" | "noimageindex"
            )
        })
}

fn short(s: &str, limit: usize) -> String {
    let mut output = String::new();
    let mut count = 0;
    for word in s.split_whitespace() {
        if count != 0 && count < limit {
            output.push(' ');
            count += 1;
        }
        for ch in word.chars().filter(|c| !c.is_control()) {
            if count == limit {
                return output;
            }
            output.push(ch);
            count += 1;
        }
    }
    output.trim_end().into()
}

fn head(source: &str) -> Option<(String, String, Option<String>)> {
    static TAGS: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("html > head > meta, html > head > title").unwrap());
    let doc = Html::parse_document(source);
    let (mut title, mut fallback, mut description, mut summary, mut image) =
        (None, None, None, None, None);
    for element in doc.select(&TAGS) {
        if element.value().name() == "title" {
            if fallback.is_none() {
                fallback = element.text().next().map(|v| short(v, 120));
            }
            continue;
        }
        let Some(value) = element.attr("content").filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        match element
            .attr("property")
            .or_else(|| element.attr("name"))
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "og:title" if title.is_none() => title = Some(short(value, 120)),
            "og:description" if description.is_none() => description = Some(short(value, 200)),
            "description" if summary.is_none() => summary = Some(short(value, 200)),
            "og:image" if image.is_none() && value.len() <= 2048 => image = Some(value.to_owned()),
            "robots" if restricted(value) => return None,
            _ => (),
        }
    }
    Some((
        title.or(fallback).filter(|s| !s.trim().is_empty())?,
        description.or(summary).unwrap_or_default(),
        image,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn link_card_reads_only_head_and_reencodes_still_pixels() {
        let html = "<title>Fallback</title><script>var a='<meta property=og:title content=script>';</script><meta property=og:title content=' One &amp; Two '><meta property=og:image content='/small.png'><meta name=description content=story><body><meta property=og:description content='ignored'>";
        assert_eq!(
            head(html),
            Some((
                "One & Two".into(),
                "story".into(),
                Some("/small.png".into())
            ))
        );
        assert_eq!(head("<title> Index </title>").unwrap().0, "Index");
        assert!(
            head("<meta name=robots content='noindex, follow'><title>private</title>").is_none()
        );
        assert!(head("<body><meta property=og:title content=body>").is_none());
        let thumb = normalize(include_bytes!("../../../assets/pwa/icon-192.png")).unwrap();
        assert_eq!(
            image::guess_format(&thumb).unwrap(),
            image::ImageFormat::Jpeg
        );
        let decoded = image::load_from_memory(&thumb).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (80, 80));
        assert!(normalize(b"<svg></svg>").is_none());
    }
}
