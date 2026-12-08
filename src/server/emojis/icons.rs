use super::{
    storage::{archive, local_asset},
    IconQuery,
};
use crate::{
    models::emoji::is_emoji_name,
    server::{
        config, db, federation, media, remote_cache, schema::remote_reaction_emojis as remote,
    },
};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    extract::{Path, Query},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use url::Url;

const FIXED_ICON_CACHE: &str = "public, max-age=300";
const VERSIONED_ICON_CACHE: &str = "public, no-cache";

fn icon_cache(etag: Option<&str>) -> &'static str {
    if etag.is_some() {
        VERSIONED_ICON_CACHE
    } else {
        FIXED_ICON_CACHE
    }
}

fn not_modified(headers: &HeaderMap, etag: Option<&str>) -> Option<Response> {
    let etag = etag?;
    media::revalidate::matches(headers, etag).then(|| {
        (
            StatusCode::NOT_MODIFIED,
            [
                (header::CACHE_CONTROL, VERSIONED_ICON_CACHE),
                (header::ETAG, etag),
            ],
        )
            .into_response()
    })
}

fn with_icon_etag(mut response: Response, etag: Option<&str>) -> Result<Response, StatusCode> {
    if let Some(etag) = etag {
        response.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(etag).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
        );
    }
    Ok(response)
}

pub async fn icon(Path(name): Path<String>, headers: HeaderMap) -> Result<Response, StatusCode> {
    let (mime, key) = local_asset(&name).await?;
    if let Some(response) =
        media::direct_redirect(&key).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Ok(response);
    }
    let etag = key
        .strip_prefix("emojis/originals/")
        .map(|revision| format!("\"{revision}\""));
    if let Some(response) = not_modified(&headers, etag.as_deref()) {
        return Ok(response);
    }
    let bytes = media::storage()
        .read(&key)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let response = emoji_response(bytes.to_bytes(), &mime, icon_cache(etag.as_deref()));
    with_icon_etag(response, etag.as_deref())
}

fn emoji_response(
    bytes: impl Into<dioxus::server::axum::body::Bytes>,
    mime: &str,
    cache: &str,
) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
            (header::CACHE_CONTROL, cache),
        ],
        bytes.into(),
    )
        .into_response()
}

fn legacy_name(path: &str) -> Option<&str> {
    let stem = path.strip_suffix(".webp")?;
    let name = stem
        .strip_suffix("@.")
        .or_else(|| stem.strip_suffix('@'))
        .unwrap_or(stem);
    is_emoji_name(name).then_some(name)
}

fn legacy_rendition(still: bool, badge: bool) -> &'static str {
    if badge {
        "badge"
    } else if still {
        "still"
    } else {
        "original"
    }
}

fn legacy_etag(key: &str, still: bool, badge: bool) -> Option<String> {
    let rendition = legacy_rendition(still, badge);
    key.strip_prefix("emojis/originals/")
        .map(|revision| format!("\"legacy-v1-{rendition}-{revision}\""))
}

pub async fn legacy_icon(
    Path(path): Path<String>,
    Query(query): Query<IconQuery>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let name = legacy_name(&path).ok_or(StatusCode::NOT_FOUND)?;
    let badge = query.badge.is_some();
    let still = query.r#static.is_some();

    if let Some(prefix) = config().misskey_emoji_proxy_path.as_deref() {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        if let Some(archive) = archive(&mut conn, name)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        {
            let mut args = url::form_urlencoded::Serializer::new(String::new());
            args.append_pair("url", &archive.icon_url);
            if badge {
                args.append_pair("badge", "1");
            } else {
                args.append_pair("emoji", "1");
                if still {
                    args.append_pair("static", "1");
                }
            }

            let suffix = if badge { "emoji.png" } else { "emoji.webp" };
            let location = format!("{prefix}/{suffix}?{}", args.finish());
            return Ok((
                StatusCode::MOVED_PERMANENTLY,
                [
                    (header::LOCATION, location),
                    (header::CACHE_CONTROL, FIXED_ICON_CACHE.to_owned()),
                ],
            )
                .into_response());
        }
    }

    let (mime, key) = local_asset(name).await?;
    if config().uses_public_media() {
        // These originals already match the legacy untransformed response.
        if !still && !badge && matches!(mime.as_str(), "image/gif" | "image/apng" | "image/webp") {
            return media::direct_redirect(&key)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .ok_or(StatusCode::SERVICE_UNAVAILABLE);
        }
        let scope = format!("legacy-emoji-v1/{}", legacy_rendition(still, badge));
        let rendition =
            remote_cache::get_or_fill(&scope, &key, remote_cache::Visibility::Public, async {
                let rendition = load_legacy_image(&key, mime, still, badge).await?;
                if local_asset(name).await?.1 != key {
                    return Err(StatusCode::NOT_FOUND);
                }
                Ok(rendition)
            })
            .await?;
        if local_asset(name).await?.1 != key {
            return Err(StatusCode::NOT_FOUND);
        }
        return rendition.respond(&headers).await;
    }

    let etag = legacy_etag(&key, still, badge);
    if let Some(response) = not_modified(&headers, etag.as_deref()) {
        return Ok(response);
    }
    let result = load_legacy_image(&key, mime, still, badge).await?;
    let response = emoji_response(result.bytes, result.mime, icon_cache(etag.as_deref()));
    with_icon_etag(response, etag.as_deref())
}

async fn load_legacy_image(
    key: &str,
    mime: String,
    still: bool,
    badge: bool,
) -> Result<media::Upload, StatusCode> {
    static SLOTS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)));
    let permit = SLOTS
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let storage = media::storage();
    let limit = config().upload_limit_bytes;
    let object = storage
        .stat(key)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let size = object.content_length();

    if size == 0 || size > limit {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let mut read = storage.read_with(key).range(0..size);
    if let Some(etag) = object.etag() {
        read = read.if_match(etag);
    }
    let bytes = read
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .to_bytes();
    if bytes.len() as u64 != size {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }

    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (bytes, mime) = legacy_image(&bytes, &mime, still, badge)?;
        Ok(media::Upload {
            bytes,
            mime,
            dimensions: None,
        })
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

fn legacy_image(
    bytes: &[u8],
    mime: &str,
    still: bool,
    badge: bool,
) -> Result<(Vec<u8>, &'static str), StatusCode> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
    use std::io::Cursor;
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid)?;
    let format = reader.format().ok_or(invalid)?;

    if !matches!(
        format,
        ImageFormat::WebP | ImageFormat::Png | ImageFormat::Gif | ImageFormat::Jpeg
    ) {
        return Err(invalid);
    }

    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);

    let decoder = reader.into_decoder().map_err(|_| invalid)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 32_000_000 {
        return Err(invalid);
    }

    if !still && !badge {
        let raw = match format {
            ImageFormat::Gif => Some("image/gif"),
            ImageFormat::WebP => Some("image/webp"),
            ImageFormat::Png
                if mime == "image/apng"
                    || image::codecs::png::PngDecoder::new(Cursor::new(bytes))
                        .map_err(|_| invalid)?
                        .is_apng()
                        .map_err(|_| invalid)? =>
            {
                Some("image/apng")
            }
            _ => None,
        };
        if let Some(mime) = raw {
            return Ok((bytes.to_vec(), mime));
        }
    }

    let frame = DynamicImage::from_decoder(decoder).map_err(|_| invalid)?;
    let (result, format, mime) = if badge {
        let mut canvas = image::RgbaImage::new(96, 96);
        let small = frame
            .resize(96, 96, image::imageops::FilterType::Triangle)
            .to_rgba8();
        image::imageops::overlay(
            &mut canvas,
            &small,
            ((96 - small.width()) / 2).into(),
            ((96 - small.height()) / 2).into(),
        );

        let mut hist = [0u16; 256];
        let samples: Vec<_> = canvas
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0;
                let y = ((54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b))
                    * u32::from(a)
                    / (256 * 255)) as u8;
                hist[usize::from(y)] += 1;
                y
            })
            .collect();

        let entropy: f64 = hist
            .iter()
            .copied()
            .filter(|&n| n > 0)
            .map(|n| {
                let p = f64::from(n) / (96.0 * 96.0);
                -p * p.log2()
            })
            .sum();

        if entropy < 0.1 {
            return Err(StatusCode::NOT_FOUND);
        }

        let lo = hist.iter().position(|&n| n > 0).unwrap_or(0) as f32;
        let hi = hist.iter().rposition(|&n| n > 0).unwrap_or(255) as f32;
        for (p, y) in canvas.pixels_mut().zip(samples) {
            let normalized = (f32::from(y) - lo) * 255.0 / (hi - lo).max(1.0);
            let value = ((normalized - 128.0) * 1.75 + 128.0).clamp(0.0, 255.0) as u8;
            *p = image::Rgba([value, value, value, value]);
        }

        (
            DynamicImage::ImageRgba8(canvas),
            ImageFormat::Png,
            "image/png",
        )
    } else {
        let image = if h > 128 {
            frame.resize(
                ((u64::from(w) * 128 / u64::from(h)).max(1)) as u32,
                128,
                image::imageops::FilterType::Triangle,
            )
        } else {
            frame
        };
        (image, ImageFormat::WebP, "image/webp")
    };
    let mut out = Cursor::new(Vec::new());
    result.write_to(&mut out, format).map_err(|_| invalid)?;
    Ok((out.into_inner(), mime))
}

pub async fn remote_icon(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !config().federation_enabled || uuid::Uuid::parse_str(&id).is_err() {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let url = remote::table
        .filter(remote::icon_id.eq(&id))
        .select(remote::icon_url)
        .first::<String>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let url = Url::parse(&url).map_err(|_| StatusCode::NOT_FOUND)?;
    // Instance federation rules gate the source before any fetch...
    if !federation::policy::allowed(&mut conn, &url, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    drop(conn);
    // Reaction icons back public posts: safe to publish anonymously.
    let cached = remote_cache::get_or_fill(
        &format!("reaction/{id}"),
        url.as_str(),
        remote_cache::Visibility::Public,
        fetch_remote_icon(url.clone()),
    )
    .await?;
    // ...and deliver only while the stored row still names this exact URL
    // on an allowed host; a change during the fill 404s.
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let current = remote::table
        .filter(remote::icon_id.eq(id))
        .select(remote::icon_url)
        .first::<String>(&mut conn)
        .await
        .ok();
    let deliverable = current.as_deref() == Some(url.as_str())
        && federation::policy::allowed(&mut conn, &url, false)
            .await
            .unwrap_or(false);
    drop(conn);
    if !deliverable {
        return Err(StatusCode::NOT_FOUND);
    }
    cached.respond(&headers).await
}

// Fill future shared by every remote emoji proxy route: capped peer fetch
// through the shared image sanitizer, so the mirror in object storage and
// the bytes handed to a browser are a re-encoded (or fully decoded and
// bounded, for animation) copy — never raw sniffed bytes or peer metadata.
pub(in crate::server) async fn fetch_remote_icon(url: Url) -> Result<media::Upload, StatusCode> {
    use federation::network::media::{download, ICON_BYTES};
    use std::sync::{Arc, LazyLock};
    use tokio::sync::Semaphore;

    static REQUESTS: Semaphore = Semaphore::const_new(32);
    static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

    let _request = REQUESTS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let permit = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        SLOTS.clone().acquire_owned(),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let (bytes, http) = download(
        url,
        HeaderMap::new(),
        federation::attachment_format::accept("image/*"),
        ICON_BYTES,
    )
    .await?;

    let max_dimension = config().media_max_dimension;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sanitize_emoji(bytes, &http, max_dimension, ICON_BYTES)
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

// Shared fill step behind every remote emoji proxy route: the peer's bytes
// go through the attachment sanitizer, which accepts only decodable raster
// images, re-encodes stills to a fresh WebP and rebuilds animations with
// peer metadata stripped, so raw sniffed bytes are never stored or served.
// An `image/*` declaration lets any raster through and the sanitizer's own
// bounds reject everything else; the caller serves Upload.mime, never the
// declaration.
fn sanitize_emoji(
    bytes: Vec<u8>,
    http: &str,
    max_dimension: u32,
    limit: usize,
) -> Result<media::Upload, StatusCode> {
    federation::attachment_format::sanitize_image(bytes, "image/*", http, max_dimension, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_emoji_bytes_are_reencoded_not_passed_through() {
        let source = {
            let frame = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                8,
                8,
                image::Rgb([10, 120, 200]),
            ));
            let mut out = std::io::Cursor::new(Vec::new());
            frame
                .write_to(&mut out, image::ImageFormat::Png)
                .expect("png encode fixture");
            out.into_inner()
        };
        let upload =
            sanitize_emoji(source.clone(), "image/png", 2560, 1 << 20).expect("png sanitizes");
        assert_eq!(upload.mime, "image/webp");
        assert_ne!(
            upload.bytes, source,
            "a still must not be mirrored verbatim"
        );
        assert!(media::emoji_mime(&upload.bytes).is_ok());
        assert!(!upload.bytes.is_empty());

        // Markup never reaches an encoder, whatever its declared type says.
        assert!(sanitize_emoji(
            b"<html><script>alert(1)</script></html>".to_vec(),
            "text/html",
            2560,
            1 << 20
        )
        .is_err());
        assert!(sanitize_emoji(
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            "image/svg+xml",
            2560,
            1 << 20
        )
        .is_err());
        assert!(sanitize_emoji(Vec::new(), "image/png", 2560, 1 << 20).is_err());
    }

    #[test]
    fn emoji_revalidation_distinguishes_replacements_and_renditions() {
        let key = "emojis/originals/cat/first";
        let original = legacy_etag(key, false, false).unwrap();
        let still = legacy_etag(key, true, false).unwrap();
        let badge = legacy_etag(key, true, true).unwrap();
        assert_eq!(
            legacy_etag(key, false, true).as_deref(),
            Some(badge.as_str())
        );
        assert_ne!(original, still);
        assert_ne!(original, badge);
        assert_ne!(still, badge);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::IF_NONE_MATCH,
            format!("\"unrelated\", W/{still}").parse().unwrap(),
        );
        let response = not_modified(&headers, Some(&still)).unwrap();
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(response.headers()[header::ETAG], still);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            VERSIONED_ICON_CACHE
        );
        assert!(not_modified(&headers, Some(&original)).is_none());
        let replacement = legacy_etag("emojis/originals/cat/second", true, false).unwrap();
        assert!(not_modified(&headers, Some(&replacement)).is_none());
        let fixed = legacy_etag("emojis/cat.webp", true, false);
        assert!(fixed.is_none());
        assert_eq!(icon_cache(fixed.as_deref()), FIXED_ICON_CACHE);
    }

    #[test]
    fn legacy_emoji_paths_keep_both_spellings_of_the_local_host() {
        for path in ["cat.webp", "cat@..webp", "cat@.webp"] {
            assert_eq!(legacy_name(path), Some("cat"));
        }
        assert_eq!(legacy_name("cat@peer.example.webp"), None);
    }
}
