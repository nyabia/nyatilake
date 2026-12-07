//! Two-spec image processing for note attachments. Standard uploads keep the
//! existing long-edge limit; the higher-quality viewer is a per-image opt-in.
//! Both paths sanitize (decode and re-encode, EXIF orientation applied, source
//! metadata dropped), never upscale, and share the timeline preview spec.
//! Video, audio, remote media and emoji keep their own pipelines.

mod animated_webp;

use super::super::auth;
use dioxus::prelude::ServerFnError;
use image::{
    AnimationDecoder, DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader,
};
use std::io::Cursor;

/// Absolute input decode bound: larger still images are rejected before the
/// full decode rather than shrunk, so one file cannot allocate unbounded.
const ABSOLUTE_DECODE_PIXELS: u64 = 64_000_000;
const ABSOLUTE_DECODE_SIDE: u32 = 16_384;
const ABSOLUTE_DECODE_ALLOC: u64 = 512 * 1024 * 1024;

/// High-quality viewer pixel cap.
const HQ_MAX_PIXELS: u64 = 32_000_000;
const ENCODE_ATTEMPTS: usize = 10;
const ANIMATION_ATTEMPTS: usize = 6;
const SHRINK_NUM: u32 = 3;
const SHRINK_DEN: u32 = 4;
const STANDARD_QUALITY: f32 = 82.0;
const PREVIEW_QUALITY: f32 = 78.0;
const BLURHASH_EDGE: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum NoteAttachmentQuality {
    /// Existing behaviour: `MEDIA_MAX_DIMENSION` long edge.
    Standard,
    /// Explicit per-image opt-in: up to the high-quality long edge.
    High,
}

#[derive(Debug)]
pub(in crate::server) struct AttachmentRendition {
    pub(in crate::server) bytes: Vec<u8>,
    pub(in crate::server) mime: &'static str,
    pub(in crate::server) dimensions: Option<(u32, u32)>,
}

#[derive(Debug)]
pub(in crate::server) struct ProcessedNoteAttachment {
    /// Viewer and ActivityPub share copy.
    pub(in crate::server) viewer: AttachmentRendition,
    /// `None` means the viewer bytes are already the preview: store one object.
    pub(in crate::server) preview: Option<AttachmentRendition>,
    pub(in crate::server) blurhash: Option<String>,
}

struct ViewerLimits {
    edge: u32,
    pixels: u64,
    bytes: usize,
    lossy_quality: Option<f32>,
}

pub(in crate::server) fn process_note_attachment(
    bytes: Vec<u8>,
    quality: NoteAttachmentQuality,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    let config = super::super::config();
    let input_cap = config.upload_limit_bytes as usize;
    if bytes.is_empty() {
        return Err(auth::error(400, "빈 파일은 첨부할 수 없습니다."));
    }
    if bytes.len() > input_cap {
        return Err(auth::error(413, "파일별 업로드 크기 제한을 초과했습니다."));
    }
    let head = &bytes[..bytes.len().min(128)];
    if let Some(mime) = super::super::original_media::audiovisual_type(head) {
        // Unchanged audio/video policy: bytes pass through untouched.
        return Ok(ProcessedNoteAttachment {
            viewer: AttachmentRendition {
                bytes,
                mime,
                dimensions: None,
            },
            preview: None,
            blurhash: None,
        });
    }
    let format = image::guess_format(head)
        .map_err(|_| auth::error(400, "지원하는 이미지·동영상·오디오 파일을 선택해 주세요."))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(auth::error(
            400,
            "PNG·APNG·JPEG·WebP·GIF 이미지만 첨부할 수 있습니다.",
        ));
    }

    let limits = viewer_limits(quality, input_cap);
    // The preview never exceeds the viewer's own long edge, so a deployment
    // that lowered MEDIA_MAX_DIMENSION cannot produce a larger preview.
    let preview_edge = config.note_attachment_preview_edge.min(limits.edge);
    let preview_bytes = config.note_attachment_preview_max_bytes as usize;

    if animation_format(&bytes, format)? {
        return animation(&bytes, format, &limits, preview_edge, preview_bytes);
    }
    still(&bytes, format, &limits, preview_edge, preview_bytes)
}

fn viewer_limits(quality: NoteAttachmentQuality, input_cap: usize) -> ViewerLimits {
    let config = super::super::config();
    match quality {
        NoteAttachmentQuality::Standard => ViewerLimits {
            edge: config.media_max_dimension,
            pixels: HQ_MAX_PIXELS,
            bytes: input_cap,
            lossy_quality: Some(STANDARD_QUALITY),
        },
        NoteAttachmentQuality::High => ViewerLimits {
            edge: config.note_attachment_hq_max_edge,
            pixels: HQ_MAX_PIXELS,
            bytes: (config.note_attachment_hq_max_bytes as usize).min(input_cap),
            lossy_quality: None,
        },
    }
}

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ABSOLUTE_DECODE_SIDE);
    limits.max_image_height = Some(ABSOLUTE_DECODE_SIDE);
    limits.max_alloc = Some(ABSOLUTE_DECODE_ALLOC);
    limits
}

fn invalid() -> ServerFnError {
    auth::error(400, "이미지 파일을 읽을 수 없습니다.")
}

fn too_large() -> ServerFnError {
    auth::error(413, "이미지가 처리 한도를 초과했습니다.")
}

/// Header-only probe: reject inputs over the absolute decode bound before
/// allocating a full pixel buffer.
fn check_bounds(width: u32, height: u32) -> Result<(), ServerFnError> {
    if width == 0 || height == 0 {
        return Err(invalid());
    }
    if width > ABSOLUTE_DECODE_SIDE
        || height > ABSOLUTE_DECODE_SIDE
        || u64::from(width) * u64::from(height) > ABSOLUTE_DECODE_PIXELS
    {
        return Err(too_large());
    }
    Ok(())
}

fn animation_format(bytes: &[u8], format: ImageFormat) -> Result<bool, ServerFnError> {
    let cursor = Cursor::new(bytes);
    match format {
        ImageFormat::Gif => Ok(true),
        ImageFormat::Png => {
            let png = image::codecs::png::PngDecoder::with_limits(cursor, decode_limits())
                .map_err(|_| invalid())?;
            png.is_apng().map_err(|_| invalid())
        }
        ImageFormat::WebP => {
            let webp = image::codecs::webp::WebPDecoder::new(cursor).map_err(|_| invalid())?;
            Ok(webp.has_animation())
        }
        _ => Ok(false),
    }
}

fn still(
    bytes: &[u8],
    format: ImageFormat,
    limits: &ViewerLimits,
    preview_edge: u32,
    preview_bytes: usize,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(decode_limits());
    let mut decoder = reader.into_decoder().map_err(|_| invalid())?;
    decoder.set_limits(decode_limits()).map_err(|_| invalid())?;
    let (width, height) = decoder.dimensions();
    check_bounds(width, height)?;

    let orientation = decoder.orientation().map_err(|_| invalid())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| invalid())?;
    // Apply EXIF orientation, then encode fresh WebP so the source metadata
    // (including the orientation tag) never reaches a browser.
    image.apply_orientation(orientation);

    let (viewer_bytes, viewer_w, viewer_h) = encode_capped(
        &image,
        limits.edge,
        limits.pixels,
        limits.bytes,
        limits.lossy_quality,
    )?;
    let viewer_len = viewer_bytes.len();
    let viewer = AttachmentRendition {
        bytes: viewer_bytes,
        mime: "image/webp",
        dimensions: Some((viewer_w, viewer_h)),
    };
    // Small images are neither upscaled nor stored twice. A small but
    // byte-heavy viewer still gets a capped preview so the timeline never
    // downloads the full viewer for a thumbnail.
    let preview = if viewer_w.max(viewer_h) <= preview_edge && viewer_len <= preview_bytes {
        None
    } else {
        let (bytes, width, height) = encode_capped(
            &image,
            preview_edge,
            u64::MAX,
            preview_bytes,
            Some(PREVIEW_QUALITY),
        )?;
        debug_assert!(bytes.len() <= preview_bytes);
        Some(AttachmentRendition {
            bytes,
            mime: "image/webp",
            dimensions: Some((width, height)),
        })
    };
    Ok(ProcessedNoteAttachment {
        viewer,
        preview,
        blurhash: encode_blurhash(&image),
    })
}

fn animation(
    bytes: &[u8],
    format: ImageFormat,
    limits: &ViewerLimits,
    preview_edge: u32,
    preview_bytes: usize,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    // Keep the first frame for the blurhash and bounded still fallback.
    let frame = first_frame(bytes, format)?;

    // Re-encode animation without metadata, retrying within the byte budget.
    let upload = if format == ImageFormat::WebP {
        animated_webp::sanitize(bytes, limits)?
    } else {
        let mime = format.to_mime_type();
        let mut edge = limits.edge;
        let mut upload = None;
        for _ in 0..ANIMATION_ATTEMPTS {
            match crate::server::federation::attachment_format::sanitize_image(
                bytes.to_vec(),
                mime,
                mime,
                edge,
                limits.bytes,
            ) {
                Ok(rendered) => {
                    upload = Some(rendered);
                    break;
                }
                Err(status)
                    if status == dioxus::server::axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE => {
                }
                Err(_) => break,
            }
            let next = (edge.saturating_mul(SHRINK_NUM) / SHRINK_DEN).max(1);
            if next == edge {
                break;
            }
            edge = next;
        }
        upload.ok_or_else(|| {
            auth::error(
                400,
                "애니메이션 이미지를 처리하지 못했습니다(형식 또는 크기 한도).",
            )
        })?
    };

    // NyatiDraw uploads animated WebP. If its sanitized viewer already fits
    // the timeline budget, use it directly instead of storing a still copy.
    let preview = if format == ImageFormat::WebP
        && upload.bytes.len() <= preview_bytes
        && upload
            .dimensions
            .is_some_and(|(w, h)| w.max(h) <= preview_edge)
    {
        None
    } else {
        let animated = if format == ImageFormat::WebP {
            let (w, h) = upload.dimensions.ok_or_else(invalid)?;
            let preview_limits = ViewerLimits {
                edge: preview_edge.min(w.max(h)),
                pixels: limits.pixels,
                bytes: preview_bytes,
                lossy_quality: None,
            };
            // Only the sanitized viewer is decoded here. Keep a usable viewer
            // even if the animation cannot fit the bounded preview budget.
            animated_webp::sanitize(&upload.bytes, &preview_limits).ok()
        } else {
            None
        };
        Some(if let Some(rendered) = animated {
            AttachmentRendition {
                bytes: rendered.bytes,
                mime: rendered.mime,
                dimensions: rendered.dimensions,
            }
        } else {
            let (bytes, w, h) = encode_capped(
                &frame,
                preview_edge,
                u64::MAX,
                preview_bytes,
                Some(PREVIEW_QUALITY),
            )?;
            AttachmentRendition {
                bytes,
                mime: "image/webp",
                dimensions: Some((w, h)),
            }
        })
    };
    Ok(ProcessedNoteAttachment {
        viewer: AttachmentRendition {
            bytes: upload.bytes,
            mime: upload.mime,
            dimensions: upload.dimensions,
        },
        preview,
        blurhash: encode_blurhash(&frame),
    })
}

fn first_frame(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, ServerFnError> {
    let cursor = Cursor::new(bytes);
    let frame = match format {
        ImageFormat::Gif => {
            let mut gif = image::codecs::gif::GifDecoder::new(cursor).map_err(|_| invalid())?;
            gif.set_limits(decode_limits()).map_err(|_| invalid())?;
            check_bounds(gif.dimensions().0, gif.dimensions().1)?;
            gif.into_frames().next()
        }
        ImageFormat::Png => {
            let png = image::codecs::png::PngDecoder::with_limits(cursor, decode_limits())
                .map_err(|_| invalid())?;
            check_bounds(png.dimensions().0, png.dimensions().1)?;
            png.apng().map_err(|_| invalid())?.into_frames().next()
        }
        ImageFormat::WebP => {
            let webp = image::codecs::webp::WebPDecoder::new(cursor).map_err(|_| invalid())?;
            check_bounds(webp.dimensions().0, webp.dimensions().1)?;
            webp.into_frames().next()
        }
        _ => return Err(invalid()),
    };
    let frame = frame.ok_or_else(invalid)?.map_err(|_| invalid())?;
    Ok(DynamicImage::ImageRgba8(frame.into_buffer()))
}

fn encode_blurhash(image: &DynamicImage) -> Option<String> {
    let (width, height) = fit(image.width(), image.height(), BLURHASH_EDGE, u64::MAX);
    let thumbnail = image::imageops::thumbnail(&BlurHashPixels(image), width, height);
    blurhash::encode(4, 3, width, height, thumbnail.as_raw()).ok()
}

struct BlurHashPixels<'a>(&'a DynamicImage);

impl GenericImageView for BlurHashPixels<'_> {
    type Pixel = image::Rgba<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let pixel = self.0.get_pixel(x, y);
        let [r, g, b, alpha] = pixel.0;
        if alpha == u8::MAX {
            return pixel;
        }

        // BlurHash ignores alpha; composite before averaging neighboring pixels.
        let matte = |value: u8| (u16::from(value) * u16::from(alpha) / 255) as u8;
        image::Rgba([matte(r), matte(g), matte(b), u8::MAX])
    }
}

/// Encodes a still WebP within the requested long edge, pixel cap and byte
/// cap, shrinking further (bounded) when the encoded bytes exceed the cap.
fn encode_capped(
    image: &DynamicImage,
    max_edge: u32,
    max_pixels: u64,
    byte_cap: usize,
    lossy_quality: Option<f32>,
) -> Result<(Vec<u8>, u32, u32), ServerFnError> {
    // Start from the image's own long edge: shrinking below it only happens
    // when the encoded bytes exceed the cap.
    let mut edge = max_edge.min(image.width().max(image.height())).max(1);
    for _ in 0..ENCODE_ATTEMPTS {
        let (width, height) = fit(image.width(), image.height(), edge, max_pixels);
        // `fit` already produced the exact aspect-preserving size, so use
        // `resize_exact`; `resize` would re-derive a bounding box and can
        // round the long edge one pixel below the limit.
        let resized = ((width, height) != image.dimensions())
            .then(|| image.resize_exact(width, height, image::imageops::FilterType::Triangle));
        let target = resized.as_ref().unwrap_or(image);
        if let Some(quality) = lossy_quality {
            let converted;
            let encoder = match target {
                DynamicImage::ImageRgb8(rgb) => webp::Encoder::from_rgb(rgb, width, height),
                DynamicImage::ImageRgba8(rgba) => webp::Encoder::from_rgba(rgba, width, height),
                _ => {
                    converted = target.to_rgba8();
                    webp::Encoder::from_rgba(&converted, width, height)
                }
            };
            let output = encoder
                .encode_simple(false, quality)
                .map_err(|_| invalid())?;
            if output.len() <= byte_cap {
                return Ok((output.to_vec(), width, height));
            }
        } else {
            let mut output = Cursor::new(Vec::new());
            target
                .write_to(&mut output, ImageFormat::WebP)
                .map_err(|_| invalid())?;
            if output.get_ref().len() <= byte_cap {
                return Ok((output.into_inner(), width, height));
            }
        }
        let next = (edge.saturating_mul(SHRINK_NUM) / SHRINK_DEN).max(1);
        if next == edge {
            break;
        }
        edge = next;
    }
    Err(too_large())
}

/// Fits within a long-edge and pixel bound without ever upscaling. Integer
/// arithmetic keeps the scaled long edge exactly at the bound instead of
/// floating-point rounding one pixel short.
fn fit(width: u32, height: u32, max_edge: u32, max_pixels: u64) -> (u32, u32) {
    let (mut w, mut h) = (width, height);
    let long = w.max(h);
    if long > max_edge {
        let scale = u64::from(max_edge);
        w = (u64::from(w) * scale / u64::from(long)).max(1) as u32;
        h = (u64::from(h) * scale / u64::from(long)).max(1) as u32;
    }
    // Pixel-bound shrink: sqrt ratio, floored, then trim one side until the
    // product fits. Terminates because the product strictly decreases.
    while u64::from(w) * u64::from(h) > max_pixels {
        let pixels = u64::from(w) * u64::from(h);
        let scale = (max_pixels as f64 / pixels as f64).sqrt();
        let nw = ((f64::from(w) * scale).floor() as u32).max(1);
        let nh = ((f64::from(h) * scale).floor() as u32).max(1);
        if (nw, nh) == (w, h) {
            if w >= h {
                w -= 1;
            } else {
                h -= 1;
            }
        } else {
            w = nw;
            h = nh;
        }
    }
    (w.min(width), h.min(height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::config::Config;
    use clap::Parser;
    use image::{codecs::gif::GifEncoder, Delay, Frame, ImageEncoder, Rgba, RgbaImage};

    fn config() {
        crate::server::CONFIG.get_or_init(|| Config::parse_from(["test"]));
    }

    fn gradient(width: u32, height: u32) -> DynamicImage {
        let mut image = RgbaImage::new(width, height);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]);
        }
        DynamicImage::ImageRgba8(image)
    }

    fn noise(width: u32, height: u32) -> DynamicImage {
        let mut image = RgbaImage::new(width, height);
        let mut state = 0x1234_5678u32;
        for pixel in image.pixels_mut() {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = Rgba([
                (state >> 24) as u8,
                (state >> 16) as u8,
                (state >> 8) as u8,
                255,
            ]);
        }
        DynamicImage::ImageRgba8(image)
    }

    fn png(image: &DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn code(error: &ServerFnError) -> u16 {
        match error {
            ServerFnError::ServerError { code, .. } => *code,
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn small_still_keeps_size_and_skips_duplicate_preview() {
        config();
        let processed =
            process_note_attachment(png(&gradient(200, 100)), NoteAttachmentQuality::Standard)
                .unwrap();
        assert_eq!(processed.viewer.mime, "image/webp");
        assert_eq!(processed.viewer.dimensions, Some((200, 100)));
        assert!(processed.preview.is_none());
    }

    #[test]
    fn still_blurhash_preserves_gradient_direction() {
        config();
        let processed =
            process_note_attachment(png(&gradient(200, 100)), NoteAttachmentQuality::Standard)
                .unwrap();
        let hash = processed.blurhash.unwrap();
        assert!(crate::models::media_blurhash::valid_media_blurhash(&hash));
        let pixels = blurhash::decode(&hash, 32, 16, 1.0).unwrap();
        let red = |x: usize| i16::from(pixels[(8 * 32 + x) * 4]);
        assert!(red(26) - red(7) > 50);
    }

    #[test]
    fn still_blurhash_ignores_invisible_rgb() {
        config();
        let make_image = |hidden| {
            let pixels = RgbaImage::from_fn(80, 48, |x, _| {
                Rgba(if x % 2 == 0 {
                    hidden
                } else {
                    [0, 190, 40, 255]
                })
            });
            process_note_attachment(
                png(&DynamicImage::ImageRgba8(pixels)),
                NoteAttachmentQuality::Standard,
            )
            .unwrap()
            .blurhash
            .unwrap()
        };
        assert_eq!(make_image([255, 0, 0, 0]), make_image([0, 0, 255, 0]));
    }

    #[test]
    fn standard_viewer_uses_existing_edge_and_preview_is_distinct() {
        config();
        let processed =
            process_note_attachment(png(&gradient(3000, 2000)), NoteAttachmentQuality::Standard)
                .unwrap();
        let (w, h) = processed.viewer.dimensions.unwrap();
        assert_eq!(w.max(h), crate::server::config().media_max_dimension);
        let preview = processed.preview.expect("large image needs a preview");
        let (pw, ph) = preview.dimensions.unwrap();
        assert!(pw.max(ph) <= crate::server::config().note_attachment_preview_edge);
        assert!(pw < w && ph < h);
        assert!(
            preview.bytes.len()
                <= crate::server::config().note_attachment_preview_max_bytes as usize
        );
    }

    #[test]
    fn high_quality_keeps_more_than_standard_edge() {
        config();
        let (w, h) =
            process_note_attachment(png(&gradient(3000, 2000)), NoteAttachmentQuality::High)
                .unwrap()
                .viewer
                .dimensions
                .unwrap();
        assert!(w > crate::server::config().media_max_dimension);
        assert_eq!((w, h), (3000, 2000));
    }

    #[test]
    fn exif_orientation_is_applied_and_metadata_dropped() {
        config();
        // Orientation 6 = rotate 90 clockwise; stored pixels are 40x20.
        let exif = [
            0x49, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x12, 0x01, 0x03, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00,
        ];
        let image = gradient(40, 20).to_rgb8();
        let mut jpeg = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        encoder.encode_image(&image).unwrap();
        let decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&jpeg)).unwrap();
        let rotated = DynamicImage::from_decoder(decoder).unwrap().rotate90();
        let upright =
            process_note_attachment(png(&rotated), NoteAttachmentQuality::Standard).unwrap();

        let processed = process_note_attachment(jpeg, NoteAttachmentQuality::Standard).unwrap();
        assert_eq!(processed.viewer.dimensions, Some((20, 40)));
        assert_eq!(processed.viewer.mime, "image/webp");
        assert_eq!(processed.blurhash.unwrap(), upright.blurhash.unwrap());
    }

    #[test]
    fn animated_gif_keeps_animation_and_gets_static_preview() {
        config();
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for shift in [0u32, 140] {
                let mut frame = RgbaImage::new(100, 60);
                for (x, _y, pixel) in frame.enumerate_pixels_mut() {
                    *pixel = Rgba([(x + shift) as u8, 40, 80, 255]);
                }
                encoder
                    .encode_frame(Frame::from_parts(
                        frame,
                        0,
                        0,
                        Delay::from_numer_denom_ms(100, 1),
                    ))
                    .unwrap();
            }
        }
        let processed = process_note_attachment(gif, NoteAttachmentQuality::Standard).unwrap();
        assert_eq!(processed.viewer.mime, "image/gif");
        let preview = processed.preview.expect("animation keeps a static preview");
        assert_eq!(preview.mime, "image/webp");
        assert_eq!(preview.dimensions, Some((100, 60)));
        let pixels = blurhash::decode(&processed.blurhash.unwrap(), 32, 16, 1.0).unwrap();
        let center = (8 * 32 + 16) * 4;
        assert!(pixels[center] < pixels[center + 2]);
    }

    #[test]
    fn audio_video_pass_through_unchanged() {
        config();
        let mut bytes = vec![0u8; 64];
        bytes[4..8].copy_from_slice(b"ftyp");
        bytes[8..12].copy_from_slice(b"isom");
        let processed =
            process_note_attachment(bytes.clone(), NoteAttachmentQuality::High).unwrap();
        assert_eq!(processed.viewer.mime, "video/mp4");
        assert_eq!(processed.viewer.bytes, bytes);
        assert!(processed.preview.is_none());
        assert!(processed.blurhash.is_none());
    }

    #[test]
    fn small_but_byte_heavy_still_gets_a_capped_preview() {
        config();
        let processed =
            process_note_attachment(png(&noise(900, 900)), NoteAttachmentQuality::High).unwrap();
        let (w, h) = processed.viewer.dimensions.unwrap();
        assert!(w.max(h) <= crate::server::config().note_attachment_preview_edge);
        assert!(
            processed.viewer.bytes.len()
                > crate::server::config().note_attachment_preview_max_bytes as usize
        );
        let preview = processed
            .preview
            .expect("byte-heavy viewer needs a smaller preview");
        let cap = crate::server::config().note_attachment_preview_max_bytes as usize;
        assert!(preview.bytes.len() <= cap);
        let (pw, ph) = preview.dimensions.unwrap();
        assert!(pw <= w && ph <= h);
    }

    #[test]
    fn standard_saves_bytes_without_changing_alpha_or_hq_pixels() {
        config();
        let mut source = noise(240, 160).into_rgba8();
        for (x, _, pixel) in source.enumerate_pixels_mut() {
            pixel[3] = (x + 1) as u8;
        }
        let image = DynamicImage::ImageRgba8(source);
        let input = png(&image);
        let standard = process_note_attachment(input.clone(), NoteAttachmentQuality::Standard)
            .unwrap()
            .viewer
            .bytes;
        let high = process_note_attachment(input, NoteAttachmentQuality::High)
            .unwrap()
            .viewer
            .bytes;
        assert!(
            standard.len() < high.len(),
            "standard={} high={}",
            standard.len(),
            high.len()
        );

        let lossy = image::load_from_memory(&standard).unwrap().into_rgba8();
        let lossless = image::load_from_memory(&high).unwrap().into_rgba8();
        let original = image.into_rgba8();
        assert_eq!(lossless, original);
        assert_eq!(lossy.dimensions(), original.dimensions());
        assert!(lossy
            .pixels()
            .zip(original.pixels())
            .all(|(a, b)| a[3] == b[3]));
    }

    #[test]
    fn preview_stays_within_its_byte_cap() {
        config();
        let processed =
            process_note_attachment(png(&noise(1200, 1200)), NoteAttachmentQuality::Standard)
                .unwrap();
        let preview = processed
            .preview
            .expect("large noise image needs a preview");
        let cap = crate::server::config().note_attachment_preview_max_bytes as usize;
        assert!(preview.bytes.len() <= cap);
        let (w, h) = preview.dimensions.unwrap();
        assert!(w.max(h) <= crate::server::config().note_attachment_preview_edge);
    }

    #[test]
    fn absolute_decode_bound_rejects_before_full_decode() {
        config();
        // A 1x1 PNG is valid; a header-declared size over the side bound is
        // rejected by the dimension check rather than allocated.
        assert!(check_bounds(1, 1).is_ok());
        assert_eq!(code(&check_bounds(0, 10).unwrap_err()), 400);
        assert_eq!(
            code(&check_bounds(ABSOLUTE_DECODE_SIDE + 1, 1).unwrap_err()),
            413
        );
        assert_eq!(code(&check_bounds(10_000, 10_000).unwrap_err()), 413);
        assert!(check_bounds(8_000, 8_000).is_ok());
    }

    #[test]
    fn oversized_transfer_is_rejected_before_decode() {
        config();
        let cap = crate::server::config().upload_limit_bytes as usize;
        let error = process_note_attachment(vec![0u8; cap + 1], NoteAttachmentQuality::Standard)
            .unwrap_err();
        assert_eq!(code(&error), 413);
    }

    #[test]
    fn unknown_bytes_are_rejected() {
        config();
        let error =
            process_note_attachment(b"not an image".to_vec(), NoteAttachmentQuality::Standard)
                .unwrap_err();
        assert_eq!(code(&error), 400);
    }

    #[test]
    fn fit_never_upscales_or_exceeds_bounds() {
        assert_eq!(fit(100, 50, 960, 32_000_000), (100, 50));
        assert_eq!(fit(1920, 1080, 960, 32_000_000), (960, 540));
        let (w, h) = fit(8000, 8000, 8192, 32_000_000);
        assert_eq!((w, h), (5656, 5656));
        assert!(u64::from(w) * u64::from(h) <= 32_000_000);
    }
}
