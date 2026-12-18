//! Two-spec image processing for note attachments. Standard uploads keep the
//! existing long-edge limit; the higher-quality viewer is a per-image opt-in.
//! Local and remote note images are decoded and re-encoded without source
//! metadata, never upscaled, and share the timeline preview spec.

pub(in crate::server) mod animated_webp;

use super::super::auth;
use super::{image_limits, Upload, MAX_IMAGE_SIDE, MAX_STILL_IMAGE_PIXELS};
use dioxus::prelude::ServerFnError;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat};
use std::io::Cursor;

/// Absolute input decode bound: larger still images are rejected before the
/// full decode rather than shrunk, so one file cannot allocate unbounded.
const LOCAL_DECODE_PIXELS: u64 = 64_000_000;
const LOCAL_DECODE_ALLOC: u64 = 512 * 1024 * 1024;

const VIEWER_MAX_PIXELS: u64 = 32_000_000;
const ENCODE_ATTEMPTS: usize = 10;
const ANIMATION_ATTEMPTS: usize = 6;
const SHRINK_NUM: u32 = 3;
const SHRINK_DEN: u32 = 4;
const STANDARD_QUALITY: f32 = 82.0;
const PREVIEW_QUALITY: f32 = 78.0;
const BLURHASH_EDGE: u32 = 32;
pub(in crate::server) const AVATAR_THUMBNAIL_EDGE: u32 = 256;
pub(in crate::server) const AVATAR_THUMBNAIL_BYTES: usize = 128 * 1024;

pub(in crate::server) fn avatar_thumbnail(bytes: &[u8]) -> Result<Upload, ServerFnError> {
    let edge = AVATAR_THUMBNAIL_EDGE;
    let cap = AVATAR_THUMBNAIL_BYTES;
    let format = image::guess_format(bytes).map_err(|_| invalid())?;
    let source = ImageSource::Peer;
    let bounds = source.decode_limits();
    let still = match animated_webp::decode(bytes, format, bounds.clone())
        .map_err(animation_error)?
    {
        animated_webp::Source::Animated(animation) => match animation.encode_capped(edge, cap) {
            Ok(upload) => return Ok(upload),
            Err(animated_webp::Error::Output | animated_webp::Error::Bounds) => {
                animated_webp::first_frame(bytes, format, bounds).map_err(animation_error)?
            }
            Err(error) => return Err(animation_error(error)),
        },
        animated_webp::Source::Still(decoder) => decode_still(decoder, source, bounds.max_alloc)?,
    };
    let (bytes, width, height) = encode_capped(&still, edge, u64::MAX, cap, Some(PREVIEW_QUALITY))?;
    Ok(Upload::webp(bytes, Some((width, height))))
}

pub(in crate::server) fn process_peer_avatar(
    bytes: &[u8],
    format: ImageFormat,
    must_animate: bool,
    max_edge: u32,
    byte_cap: usize,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    process_image(
        bytes,
        format,
        ViewerLimits {
            edge: max_edge,
            bytes: byte_cap,
            lossy_quality: None,
        },
        AVATAR_THUMBNAIL_EDGE,
        AVATAR_THUMBNAIL_BYTES,
        ImageSource::Peer,
        must_animate,
    )
}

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
    bytes: usize,
    lossy_quality: Option<f32>,
}

impl ViewerLimits {
    fn standard(edge: u32, bytes: usize) -> Self {
        Self {
            edge,
            bytes,
            lossy_quality: Some(STANDARD_QUALITY),
        }
    }
}

#[derive(Clone, Copy)]
enum ImageSource {
    Local,
    Peer,
}

impl ImageSource {
    fn decode_limits(self) -> image::Limits {
        let mut limits = image_limits();
        if matches!(self, Self::Local) {
            limits.max_alloc = Some(LOCAL_DECODE_ALLOC);
        }
        limits
    }

    fn max_still_pixels(self) -> u64 {
        match self {
            Self::Local => LOCAL_DECODE_PIXELS,
            Self::Peer => MAX_STILL_IMAGE_PIXELS,
        }
    }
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

    process_image(
        &bytes,
        format,
        viewer_limits(quality, input_cap),
        config.note_attachment_preview_edge,
        config.note_attachment_preview_max_bytes as usize,
        ImageSource::Local,
        false,
    )
}

pub(in crate::server) fn process_peer_image(
    bytes: &[u8],
    format: ImageFormat,
    must_animate: bool,
    max_edge: u32,
    byte_cap: usize,
    preview_edge: u32,
    preview_bytes: usize,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    process_image(
        bytes,
        format,
        ViewerLimits::standard(max_edge, byte_cap),
        preview_edge,
        preview_bytes,
        ImageSource::Peer,
        must_animate,
    )
}

pub(in crate::server) fn process_peer_icon(
    bytes: &[u8],
    format: ImageFormat,
    must_animate: bool,
    max_edge: u32,
    byte_cap: usize,
) -> Result<Upload, ServerFnError> {
    let source = ImageSource::Peer;
    let bounds = source.decode_limits();
    match animated_webp::decode(bytes, format, bounds.clone()).map_err(animation_error)? {
        animated_webp::Source::Animated(animation) => animation
            .encode_capped(max_edge, byte_cap)
            .map_err(animation_error),
        animated_webp::Source::Still(decoder) => {
            if must_animate {
                return Err(invalid());
            }
            let image = decode_still(decoder, source, bounds.max_alloc)?;
            let (bytes, width, height) =
                encode_capped(&image, max_edge, MAX_STILL_IMAGE_PIXELS, byte_cap, None)?;
            Ok(Upload::webp(bytes, Some((width, height))))
        }
    }
}

fn process_image(
    bytes: &[u8],
    format: ImageFormat,
    limits: ViewerLimits,
    preview_edge: u32,
    preview_bytes: usize,
    source: ImageSource,
    must_animate: bool,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(auth::error(
            400,
            "PNG·APNG·JPEG·WebP·GIF 이미지만 첨부할 수 있습니다.",
        ));
    }

    let preview_edge = preview_edge.min(limits.edge);
    let bounds = source.decode_limits();
    match animated_webp::decode(bytes, format, bounds.clone()).map_err(animation_error)? {
        animated_webp::Source::Animated(animated) => {
            let upload = animated
                .encode_capped(limits.edge, limits.bytes)
                .map_err(animation_error)?;
            let first = matches!(source, ImageSource::Local)
                .then(|| animated_webp::first_frame(bytes, format, bounds.clone()))
                .transpose()
                .map_err(animation_error)?;
            animation(upload, first.as_ref(), preview_edge, preview_bytes, bounds)
        }
        animated_webp::Source::Still(decoder) => {
            if must_animate {
                return Err(invalid());
            }
            let image = decode_still(decoder, source, bounds.max_alloc)?;
            still(&image, &limits, preview_edge, preview_bytes, source)
        }
    }
}

fn viewer_limits(quality: NoteAttachmentQuality, input_cap: usize) -> ViewerLimits {
    let config = super::super::config();
    match quality {
        NoteAttachmentQuality::Standard => {
            ViewerLimits::standard(config.media_max_dimension, input_cap)
        }
        NoteAttachmentQuality::High => ViewerLimits {
            edge: config.note_attachment_hq_max_edge,
            bytes: (config.note_attachment_hq_max_bytes as usize).min(input_cap),
            lossy_quality: None,
        },
    }
}

fn animation_error(error: animated_webp::Error) -> ServerFnError {
    match error {
        animated_webp::Error::Invalid => invalid(),
        animated_webp::Error::Bounds | animated_webp::Error::Output => too_large(),
    }
}

fn invalid() -> ServerFnError {
    auth::error(400, "이미지 파일을 읽을 수 없습니다.")
}

fn too_large() -> ServerFnError {
    auth::error(413, "이미지가 처리 한도를 초과했습니다.")
}

/// Header-only probe: reject inputs over the absolute decode bound before
/// allocating a full pixel buffer.
fn check_bounds(width: u32, height: u32, source: ImageSource) -> Result<(), ServerFnError> {
    if width == 0 || height == 0 {
        return Err(invalid());
    }
    if width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > source.max_still_pixels()
    {
        return Err(too_large());
    }
    Ok(())
}

fn decode_still(
    mut decoder: impl ImageDecoder,
    source: ImageSource,
    max_alloc: Option<u64>,
) -> Result<DynamicImage, ServerFnError> {
    let (width, height) = decoder.dimensions();
    check_bounds(width, height, source)?;
    if max_alloc.is_some_and(|cap| decoder.total_bytes() > cap) {
        return Err(too_large());
    }

    let orientation = decoder.orientation().map_err(|_| invalid())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| invalid())?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn still(
    image: &DynamicImage,
    limits: &ViewerLimits,
    preview_edge: u32,
    preview_bytes: usize,
    source: ImageSource,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    let (viewer_bytes, viewer_w, viewer_h) = encode_capped(
        image,
        limits.edge,
        VIEWER_MAX_PIXELS,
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
            image,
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
        blurhash: match source {
            ImageSource::Local => encode_blurhash(image),
            ImageSource::Peer => None,
        },
    })
}

fn animation(
    upload: Upload,
    first_frame: Option<&DynamicImage>,
    preview_edge: u32,
    preview_bytes: usize,
    bounds: image::Limits,
) -> Result<ProcessedNoteAttachment, ServerFnError> {
    let (w, h) = upload.dimensions.ok_or_else(invalid)?;
    let preview = if upload.bytes.len() <= preview_bytes && w.max(h) <= preview_edge {
        None
    } else {
        let edge = preview_edge.min(w.max(h));
        let rendered =
            animated_webp::decode_animation(&upload.bytes, ImageFormat::WebP, bounds.clone())
                .and_then(|animation| animation.encode_capped(edge, preview_bytes));
        let preview = match rendered {
            Ok(rendered) => AttachmentRendition {
                bytes: rendered.bytes,
                mime: rendered.mime,
                dimensions: rendered.dimensions,
            },
            Err(animated_webp::Error::Output) => {
                let decoded;
                let frame = if let Some(frame) = first_frame {
                    frame
                } else {
                    decoded = animated_webp::first_frame(&upload.bytes, ImageFormat::WebP, bounds)
                        .map_err(animation_error)?;
                    &decoded
                };
                let (bytes, w, h) =
                    encode_capped(frame, edge, u64::MAX, preview_bytes, Some(PREVIEW_QUALITY))?;
                AttachmentRendition {
                    bytes,
                    mime: "image/webp",
                    dimensions: Some((w, h)),
                }
            }
            Err(error) => return Err(animation_error(error)),
        };
        Some(preview)
    };
    Ok(ProcessedNoteAttachment {
        viewer: AttachmentRendition {
            bytes: upload.bytes,
            mime: upload.mime,
            dimensions: upload.dimensions,
        },
        preview,
        blurhash: first_frame.and_then(encode_blurhash),
    })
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
        let fitted_edge = width.max(height);
        let next = (fitted_edge.saturating_mul(SHRINK_NUM) / SHRINK_DEN).max(1);
        if next == fitted_edge {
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
    fn avatar_preview_caps_timeline_transfer_without_reducing_detail() {
        let original = noise(720, 480);
        let mut png = Cursor::new(Vec::new());
        original.write_to(&mut png, ImageFormat::Png).unwrap();
        let remote =
            process_peer_avatar(png.get_ref(), ImageFormat::Png, false, 1024, 4 << 20).unwrap();
        assert_eq!(remote.viewer.dimensions, Some((720, 480)));
        assert_eq!(
            image::load_from_memory(&remote.viewer.bytes)
                .unwrap()
                .into_rgba8(),
            original.into_rgba8(),
        );
        let remote_preview = remote.preview.unwrap();
        let local = avatar_thumbnail(png.get_ref()).unwrap();
        for (bytes, dimensions) in [
            (remote_preview.bytes, remote_preview.dimensions),
            (local.bytes, local.dimensions),
        ] {
            assert_eq!(dimensions, Some((256, 170)));
            assert!(bytes.len() <= AVATAR_THUMBNAIL_BYTES);
            assert_eq!(
                image::load_from_memory(&bytes).unwrap().dimensions(),
                (256, 170)
            );
        }
    }

    #[test]
    fn local_avatar_thumbnail_preserves_animation_within_work_budget() {
        for (count, animated) in [(2, true), (601, false)] {
            let mut gif = Vec::new();
            {
                let mut encoder = GifEncoder::new(&mut gif);
                for index in 0..count {
                    let color = if index % 2 == 0 {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 255, 255]
                    };
                    encoder
                        .encode_frame(Frame::from_parts(
                            RgbaImage::from_pixel(8, 4, Rgba(color)),
                            0,
                            0,
                            Delay::from_numer_denom_ms(100, 1),
                        ))
                        .unwrap();
                }
            }
            let thumbnail = avatar_thumbnail(&gif).unwrap();
            assert_eq!(thumbnail.dimensions, Some((8, 4)));
            assert!(thumbnail.bytes.len() <= AVATAR_THUMBNAIL_BYTES);
            let decoded =
                image::codecs::webp::WebPDecoder::new(Cursor::new(thumbnail.bytes)).unwrap();
            assert_eq!(decoded.has_animation(), animated);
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
    fn small_gif_uses_the_same_animated_webp_for_viewer_and_preview() {
        use image::AnimationDecoder;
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
        assert_eq!(processed.viewer.mime, "image/webp");
        assert_eq!(processed.viewer.dimensions, Some((100, 60)));
        assert!(processed.preview.is_none());
        let decoder =
            image::codecs::webp::WebPDecoder::new(Cursor::new(&processed.viewer.bytes)).unwrap();
        assert!(matches!(
            decoder.loop_count(),
            image::metadata::LoopCount::Infinite
        ));
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [0, 40, 80, 255]);
        assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [140, 40, 80, 255]);
        assert!(frames
            .iter()
            .all(|frame| frame.delay().numer_denom_ms() == (100, 1)));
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
        let local = |w, h| check_bounds(w, h, ImageSource::Local);
        let peer = |w, h| check_bounds(w, h, ImageSource::Peer);
        assert!(local(1, 1).is_ok());
        assert_eq!(code(&local(0, 10).unwrap_err()), 400);
        assert_eq!(code(&local(MAX_IMAGE_SIDE + 1, 1).unwrap_err()), 413);
        assert_eq!(code(&local(10_000, 10_000).unwrap_err()), 413);
        assert!(local(8_000, 8_000).is_ok());
        assert!(peer(8_000, 4_000).is_ok());
        assert_eq!(code(&peer(8_000, 4_001).unwrap_err()), 413);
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
