use crate::server::media::note_attachment::{self, AttachmentRendition, ProcessedNoteAttachment};
use crate::server::{media, original_media};
use dioxus::server::axum::http::StatusCode;

pub(super) fn normalized(mime: &str) -> &str {
    match mime {
        "audio/opus" | "application/ogg" => "audio/ogg",
        "audio/mp3" => "audio/mpeg",
        "video/x-m4v" => "video/mp4",
        "application/x-matroska" | "video/matroska" => "video/x-matroska",
        other => other,
    }
}

pub(in crate::server) fn accept(declared: &str) -> &'static str {
    let mime = normalized(declared);
    if mime.starts_with("audio/") {
        "audio/ogg,audio/opus,audio/mpeg,audio/mp3,application/ogg"
    } else if mime.starts_with("video/") {
        "video/mp4,video/x-m4v,video/quicktime,video/webm,video/x-matroska,video/matroska,application/x-matroska"
    } else {
        "image/png,image/apng,image/jpeg,image/webp,image/gif"
    }
}

fn matches(declared: &str, actual: &str) -> bool {
    let mime = normalized(declared);
    mime == actual
        || mime
            .strip_suffix('*')
            .is_some_and(|prefix| actual.starts_with(prefix))
        || matches!(
            (mime, actual),
            ("image/apng", "image/png") | ("image/png", "image/apng")
        )
}

fn declared_matches(declared: &str, http: &str, actual: &str) -> bool {
    matches(declared, actual)
        && (http.is_empty() || http == "application/octet-stream" || matches(http, actual))
}

fn iso_media(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    let mut structure = false;
    let mut data = false;
    while rest.len() >= 8 {
        let tag = &rest[4..8];
        let short = u32::from_be_bytes(rest[..4].try_into().unwrap());
        let (size, header) = match short {
            0 => (rest.len() as u64, 8),
            1 if rest.len() >= 16 => (u64::from_be_bytes(rest[8..16].try_into().unwrap()), 16),
            1 => return false,
            value => (u64::from(value), 8),
        };
        if size < header || size > rest.len() as u64 {
            return false;
        }
        structure |= matches!(tag, b"moov" | b"moof") && size > header;
        data |= tag == b"mdat" && size > header;
        rest = &rest[size as usize..];
    }
    rest.is_empty() && structure && data
}

fn audio_ogg(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    let mut first = true;
    while !rest.is_empty() {
        if rest.get(..5) != Some(b"OggS\0") || rest.len() < 27 {
            return false;
        }
        let count = usize::from(rest[26]);
        let Some(segments) = rest.get(27..27 + count) else {
            return false;
        };
        let size = segments.iter().map(|&n| usize::from(n)).sum::<usize>();
        let Some(body) = rest.get(27 + count..27 + count + size) else {
            return false;
        };
        if first
            && !(body.starts_with(b"OpusHead")
                || body.starts_with(b"\x01vorbis")
                || body.starts_with(b"\x7fFLAC")
                || body.starts_with(b"Speex   "))
        {
            return false;
        }
        first = false;
        rest = &rest[27 + count + size..];
    }
    !first
}

fn mp3(bytes: &[u8]) -> bool {
    let mut data = bytes;
    if data.starts_with(b"ID3") {
        let Some(tag) = data.get(6..10) else {
            return false;
        };
        if tag.iter().any(|&b| b > 127) {
            return false;
        }
        let size = tag
            .iter()
            .fold(0usize, |len, b| (len << 7) | usize::from(*b));
        let footer = usize::from(data[3] == 4 && data[5] & 0x10 != 0) * 10;
        let Some(body) = data.get(10 + size + footer..) else {
            return false;
        };
        data = body;
    }

    let Some(h) = data.get(..4) else {
        return false;
    };
    let version = h[1] >> 3 & 3;
    let bitrate = usize::from(h[2] >> 4);
    let frequency = usize::from(h[2] >> 2 & 3);
    if h[0] != 255
        || h[1] & 0xe0 != 0xe0
        || version == 1
        || h[1] >> 1 & 3 != 1
        || bitrate == 0
        || bitrate == 15
        || frequency == 3
    {
        return false;
    }

    let rate = if version == 3 {
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ][bitrate]
    } else {
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160][bitrate]
    };
    let sample = [44100, 48000, 32000][frequency]
        / match version {
            3 => 1,
            2 => 2,
            _ => 4,
        };
    let frame =
        if version == 3 { 144000 } else { 72000 } * rate / sample + usize::from(h[2] >> 1 & 1);
    frame <= data.len()
}

fn container(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "video/mp4" | "video/quicktime" => iso_media(bytes),
        "video/webm" | "video/x-matroska" => {
            let marker = [0x18, 0x53, 0x80, 0x67];
            bytes[..bytes.len().min(4096)]
                .windows(4)
                .any(|w| w == marker)
                && bytes.windows(4).any(|w| w == [0x1f, 0x43, 0xb6, 0x75])
        }
        "audio/ogg" => audio_ogg(bytes),
        "audio/mpeg" => mp3(bytes),
        _ => false,
    }
}

fn image_format(head: &[u8], declared: &str, http: &str) -> Result<image::ImageFormat, StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    let format = image::guess_format(head).map_err(|_| invalid)?;
    if !declared_matches(declared, http, format.to_mime_type()) {
        return Err(invalid);
    }
    Ok(format)
}

/// Sanitizes remote bytes for storage as this instance's own copy.
///
/// Stills and animations are re-encoded as WebP without peer metadata.
/// Audio and video keep the peer's bytes only after a structural container parse.
pub(super) fn sanitize(
    bytes: Vec<u8>,
    declared: &str,
    http: &str,
    max_dimension: u32,
    limit: usize,
    preview_edge: u32,
    preview_limit: usize,
) -> Result<ProcessedNoteAttachment, StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    let head = &bytes[..bytes.len().min(128)];
    if let Some(mime) = original_media::audiovisual_type(head) {
        if !container(mime, &bytes)
            || !declared_matches(declared, http, mime)
            || bytes.len() > limit
        {
            return Err(invalid);
        }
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

    let format = image_format(head, declared, http)?;
    note_attachment::process_peer_image(
        &bytes,
        format,
        declared == "image/apng",
        max_dimension,
        limit,
        preview_edge,
        preview_limit,
    )
    .map_err(|_| invalid)
}

pub(super) fn sanitize_avatar(
    bytes: Vec<u8>,
    declared: &str,
    http: &str,
    max_dimension: u32,
    limit: usize,
) -> Result<ProcessedNoteAttachment, StatusCode> {
    let head = &bytes[..bytes.len().min(128)];
    let format = image_format(head, declared, http)?;
    note_attachment::process_peer_avatar(
        &bytes,
        format,
        declared == "image/apng",
        max_dimension,
        limit,
    )
    .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)
}

/// Image sanitization for profile banners and emoji, without previews.
pub(in crate::server) fn sanitize_image(
    bytes: Vec<u8>,
    declared: &str,
    http: &str,
    max_dimension: u32,
    limit: usize,
) -> Result<media::Upload, StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    let head = &bytes[..bytes.len().min(128)];
    if original_media::audiovisual_type(head).is_some() {
        return Err(invalid);
    }
    let format = image_format(head, declared, http)?;
    note_attachment::process_peer_icon(
        &bytes,
        format,
        declared == "image/apng",
        max_dimension,
        limit,
    )
    .map_err(|_| invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, DynamicImage, ImageFormat};
    use std::io::Cursor;

    fn animated_gif(frames: usize) -> Vec<u8> {
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif)
            .encode_frames((0..frames).map(|index| {
                let rgb = if index == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                image::Frame::new(image::RgbaImage::from_pixel(8, 2, image::Rgba(rgb)))
            }))
            .unwrap();
        gif
    }

    #[test]
    fn a_header_alone_does_not_establish_playable_media() {
        for (mime, bytes) in [
            ("video/mp4", b"\x00\x00\x00\x18ftypisom".as_slice()),
            ("video/webm", b"\x1a\x45\xdf\xa3webm"),
            ("audio/ogg", b"OggS\x00"),
            ("audio/mpeg", b"ID3"),
        ] {
            assert!(sanitize(bytes.to_vec(), mime, mime, 256, 4096, 64, 4096).is_err());
        }
    }

    #[test]
    fn m4v_alias_requires_mp4_boxes_and_serves_as_mp4() {
        let m4v = b"\0\0\0\x14ftypM4V \0\0\0\x01isom\0\0\0\x09moovx\0\0\0\x09mdatx";
        for (declared, http) in [("video/mp4", "video/x-m4v"), ("video/x-m4v", "video/mp4")] {
            let result = sanitize(m4v.to_vec(), declared, http, 256, 4096, 64, 4096).unwrap();
            assert_eq!(result.viewer.mime, "video/mp4");
            assert_eq!(result.viewer.bytes, m4v);
            assert!(result.preview.is_none());
        }
        assert!(sanitize(
            m4v[..20].to_vec(),
            "video/x-m4v",
            "video/x-m4v",
            256,
            4096,
            64,
            4096
        )
        .is_err());
        assert!(sanitize(
            m4v.to_vec(),
            "video/x-m4v",
            "image/png",
            256,
            4096,
            64,
            4096
        )
        .is_err());
    }

    #[test]
    fn animations_are_reencoded_so_peer_metadata_cannot_ride_along() {
        let mut gif = animated_gif(3);
        // A GIF comment extension before the trailer: the exact metadata a
        // copy-through sanitizer would deliver from our own bucket.
        let body = b"spied!";
        let trailer = gif.len() - 1;
        gif.splice(
            trailer..trailer,
            [0x21, 0xFE, body.len() as u8]
                .into_iter()
                .chain(body.iter().copied())
                .chain([0x00]),
        );
        assert!(gif.windows(6).any(|w| w == b"spied!"));
        let result = sanitize(gif, "image/gif", "image/gif", 256, 1 << 20, 4, 4096).unwrap();
        assert_eq!(result.viewer.dimensions, Some((8, 2)));
        let preview = result.preview.unwrap();
        assert_eq!(preview.dimensions, Some((4, 1)));
        for rendition in [result.viewer, preview] {
            assert_eq!(rendition.mime, "image/webp");
            assert!(!rendition.bytes.windows(6).any(|w| w == b"spied!"));
            let decoder =
                image::codecs::webp::WebPDecoder::new(Cursor::new(rendition.bytes)).unwrap();
            assert_eq!(decoder.into_frames().collect_frames().unwrap().len(), 3);
        }
    }

    #[test]
    fn stills_re_encode_and_apng_must_actually_animate() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(400, 200)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let result = sanitize(
            png.get_ref().clone(),
            "image/png",
            "image/png",
            100,
            1 << 20,
            128,
            4096,
        )
        .unwrap();
        assert_eq!(result.viewer.mime, "image/webp");
        assert_eq!(result.viewer.dimensions, Some((100, 50)));
        assert!(result.preview.is_none());

        for (declared, http) in [
            ("image/apng", ""),
            ("image/jpeg", ""),
            ("image/png", "image/gif"),
        ] {
            assert_eq!(
                sanitize(
                    png.get_ref().clone(),
                    declared,
                    http,
                    256,
                    1 << 20,
                    128,
                    4096
                )
                .err(),
                Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
            );
        }
    }

    #[test]
    fn apng_preserves_moving_opacity_and_fractional_frame_timing() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        // Two pixels swapping opacity at 24 fps, three frames, three plays.
        let png = STANDARD
            .decode(concat!(
                "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAACGFjVEwAAAADAAAAA1fk63oA",
                "AAAaZmNUTAAAAAAAAAACAAAAAQAAAAAAAAAAAAEAGAAA5ovBZwAAABFJREFUeJxjqH7O/7/6",
                "Ob8vABSTBC8KqnbqAAAAGmZjVEwAAAABAAAAAgAAAAEAAAAAAAAAAAABABgAAH34K7MAAAAV",
                "ZmRBVAAAAAJ4nGOofs7vW/2c/z8AEcsEL+Pv8n0AAAAaZmNUTAAAAAMAAAACAAAAAQAAAAAA",
                "AAAAAAEAGAAAkG74WgAAABVmZEFUAAAABHicY6h+zv+/+jm/LwAUkwQv6QxbwQAAAABJRU5ErkJggg=="
            ))
            .unwrap();
        let result = sanitize(png, "image/apng", "image/png", 256, 4096, 128, 4096).unwrap();
        assert_eq!(result.viewer.mime, "image/webp");
        assert!(result.preview.is_none());
        let decoder =
            image::codecs::webp::WebPDecoder::new(Cursor::new(result.viewer.bytes)).unwrap();
        assert!(
            matches!(decoder.loop_count(), image::metadata::LoopCount::Finite(n) if n.get() == 3)
        );
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (alpha, ms)) in
            frames
                .iter()
                .zip([([255, 77], 42), ([77, 255], 41), ([255, 77], 42)])
        {
            assert_eq!(frame.delay().numer_denom_ms(), (ms, 1));
            for (pixel, expected) in frame.buffer().pixels().zip(alpha) {
                assert_eq!(pixel.0, [123, 231, 15, expected]);
            }
        }
    }

    fn noisy_pixels(width: u32, height: u32) -> image::RgbImage {
        let mut state = 0x1234_5678u32;
        image::RgbImage::from_fn(width, height, |_, _| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8])
        })
    }

    #[test]
    fn lossy_peer_webp_is_reencoded_without_lossless_inflation() {
        let pixels = noisy_pixels(320, 200);
        let source = webp::Encoder::from_rgb(pixels.as_raw(), 320, 200)
            .encode_simple(false, 68.0)
            .unwrap()
            .to_vec();
        let source_len = source.len();
        let result =
            sanitize(source.clone(), "image/webp", "", 320, 1 << 20, 320, 1 << 20).unwrap();
        let viewer = &result.viewer;
        assert_eq!(viewer.dimensions, Some((320, 200)));
        assert_ne!(viewer.bytes, source);
        assert!(viewer.bytes.len() < 2 * source_len);
        assert!(result.preview.is_none());
    }

    #[test]
    fn peer_viewer_and_icon_shrink_an_inflating_animation_without_flattening_it() {
        let (width, height) = (96, 64);
        let first = noisy_pixels(width, height);
        let mut second = first.clone();
        for pixel in second.pixels_mut() {
            pixel.0 = pixel.0.map(|component| 255 - component);
        }

        let mut config = webp::WebPConfig::new().unwrap();
        config.quality = 35.0;
        let mut encoder = webp::AnimEncoder::new(width, height, &config);
        encoder.set_loop_count(3);
        encoder.add_frame(webp::AnimFrame::from_rgb(first.as_raw(), width, height, 0));
        encoder.add_frame(webp::AnimFrame::from_rgb(
            second.as_raw(),
            width,
            height,
            110,
        ));
        let source = encoder.encode().to_vec();

        let full = sanitize_image(source.clone(), "image/webp", "", 4096, 1 << 20).unwrap();
        assert_eq!(full.dimensions, Some((width, height)));
        let cap = full.bytes.len() - 1;
        assert!(source.len() <= cap, "only the re-encode exceeds the cap");

        let note = sanitize(source.clone(), "image/webp", "", 4096, cap, 4096, cap).unwrap();
        let icon = sanitize_image(source, "image/webp", "image/webp", 4096, cap).unwrap();
        for (bytes, dimensions) in [
            (note.viewer.bytes, note.viewer.dimensions),
            (icon.bytes, icon.dimensions),
        ] {
            assert!(bytes.len() <= cap);
            let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).unwrap();
            assert!(matches!(
                decoder.loop_count(),
                image::metadata::LoopCount::Finite(count) if count.get() == 3
            ));

            let frames = decoder.into_frames().collect_frames().unwrap();
            assert_eq!(frames.len(), 2);
            let shrunk = frames[0].buffer().dimensions();
            assert_eq!(dimensions, Some(shrunk));
            assert!(shrunk.0 < width && shrunk.1 < height);
            assert_eq!(frames[0].delay().numer_denom_ms(), (110, 1));
            assert_ne!(frames[0].buffer(), frames[1].buffer());
        }
    }

    #[test]
    fn peer_icon_preserves_normal_pixels_and_shrinks_when_only_the_re_encode_overflows() {
        let (width, height) = (128, 96);
        let pixels = noisy_pixels(width, height);
        let source = webp::Encoder::from_rgb(pixels.as_raw(), width, height)
            .encode_simple(false, 35.0)
            .unwrap()
            .to_vec();
        let full = sanitize_image(source.clone(), "image/*", "image/webp", 4096, 1 << 20).unwrap();
        assert_eq!(full.dimensions, Some((width, height)));
        assert_eq!(
            image::load_from_memory(&full.bytes).unwrap().into_rgba8(),
            image::load_from_memory(&source).unwrap().into_rgba8()
        );
        let cap = full.bytes.len() - 1;
        assert!(source.len() <= cap, "only the re-encode exceeds the cap");

        let shrunk = sanitize_image(source, "image/*", "image/webp", 4096, cap).unwrap();
        assert_eq!(shrunk.mime, "image/webp");
        assert!(shrunk.bytes.len() <= cap);
        let decoded = image::load_from_memory(&shrunk.bytes).unwrap();
        assert_eq!(shrunk.dimensions, Some((decoded.width(), decoded.height())));
        assert!(decoded.width() < width && decoded.height() < height);
    }

    #[test]
    fn preview_is_bounded_by_edge_and_bytes_independently() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(noisy_pixels(256, 192))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        for (edge, cap) in [(96, 1 << 20), (256, 1200)] {
            let result = sanitize(
                png.get_ref().clone(),
                "image/png",
                "",
                256,
                1 << 20,
                edge,
                cap,
            )
            .unwrap();
            assert_eq!(result.viewer.dimensions, Some((256, 192)));
            let preview = result.preview.expect("the viewer exceeds a preview limit");
            let decoded =
                image::load_from_memory_with_format(&preview.bytes, ImageFormat::WebP).unwrap();
            assert_eq!(
                preview.dimensions,
                Some((decoded.width(), decoded.height()))
            );
            assert!(decoded.width().max(decoded.height()) <= edge);
            assert!(preview.bytes.len() <= cap);
        }
    }

    #[test]
    fn animation_falls_back_to_a_still_preview_but_not_a_still_viewer() {
        let gif = animated_gif(3);
        let result = sanitize(gif.clone(), "image/gif", "", 256, 4096, 8, 128).unwrap();
        let viewer =
            image::codecs::webp::WebPDecoder::new(Cursor::new(result.viewer.bytes)).unwrap();
        assert_eq!(viewer.into_frames().collect_frames().unwrap().len(), 3);
        let preview = result.preview.unwrap();
        assert!(preview.bytes.len() <= 128);
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(preview.bytes)).unwrap();
        assert!(!decoder.has_animation());
        let first = DynamicImage::from_decoder(decoder).unwrap().into_rgba8();
        let [red, _, blue, _] = first.get_pixel(0, 0).0;
        assert!(red > blue, "preview must show the red first frame");

        assert!(sanitize(gif, "image/gif", "", 256, 64, 8, 128).is_err());
    }

    #[test]
    fn peer_animations_over_the_frame_budget_are_rejected() {
        let gif = animated_gif(601);
        assert_eq!(
            sanitize(gif, "image/gif", "", 256, 1 << 20, 8, 4096).err(),
            Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
    }

    #[test]
    fn image_sanitizer_rejects_av_mime_mismatches_and_impossible_output_caps() {
        assert_eq!(
            sanitize_image(
                b"\x00\x00\x00\x18ftypisom".to_vec(),
                "image/*",
                "",
                256,
                4096
            )
            .err(),
            Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(4, 4)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        for (declared, http, cap) in [
            ("image/jpeg", "", 4096),
            ("image/png", "image/gif", 4096),
            ("image/apng", "image/png", 4096),
            ("image/png", "", 20),
        ] {
            assert_eq!(
                sanitize_image(png.get_ref().clone(), declared, http, 256, cap).err(),
                Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
            );
        }
        assert_eq!(
            sanitize_image(animated_gif(4), "image/gif", "", 256, 64).err(),
            Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
    }

    #[test]
    fn structured_audio_video_still_passes_through() {
        // One page matching the structural walk in `audio_ogg`: 26-byte
        // preamble, a single segment of eight body bytes.
        let mut ogg = Vec::new();
        ogg.extend_from_slice(b"OggS\0");
        ogg.extend_from_slice(&[0u8; 21]);
        ogg.extend_from_slice(&[1, 8]);
        ogg.extend_from_slice(b"OpusHead");
        let result = sanitize(ogg.clone(), "audio/*", "audio/ogg", 256, 4096, 64, 4096).unwrap();
        assert_eq!(result.viewer.mime, "audio/ogg");
        assert_eq!(result.viewer.bytes, ogg);
        assert!(result.preview.is_none());
        // Over the byte budget it is refused rather than stored oversized.
        assert!(sanitize(ogg, "audio/*", "audio/ogg", 256, 8, 64, 4096).is_err());
    }
}
