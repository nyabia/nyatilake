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

/// Decode bounds for peer pixels; mirrors the local upload limits so a peer
/// cannot spend more memory than a local account may spend on itself.
fn decoder_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ANIMATION_SIDE);
    limits.max_image_height = Some(MAX_ANIMATION_SIDE);
    limits.max_alloc = Some(192 * 1024 * 1024);
    limits
}

const MAX_ANIMATION_SIDE: u32 = 16_384;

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
) -> Result<media::Upload, StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    let head = &bytes[..bytes.len().min(128)];
    if let Some(mime) = original_media::audiovisual_type(head) {
        if !container(mime, &bytes)
            || !declared_matches(declared, http, mime)
            || bytes.len() > limit
        {
            return Err(invalid);
        }
        return Ok(media::Upload {
            bytes,
            mime,
            dimensions: None,
        });
    }
    sanitize_image(bytes, declared, http, max_dimension, limit)
}

/// Image half of [`sanitize`], shared with the profile-image and emoji
/// workers. Non-images, including AV headers, are rejected; the served type
/// is the returned `Upload.mime`, never the peer's claim.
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
    let format = image::guess_format(head).map_err(|_| invalid)?;
    if !declared_matches(declared, http, format.to_mime_type()) {
        return Err(invalid);
    }
    if let Some(upload) = media::note_attachment::animated_webp::encode(
        &bytes,
        format,
        decoder_limits(),
        max_dimension,
        limit,
    )
    .map_err(|_| invalid)?
    {
        return Ok(upload);
    }
    if declared == "image/apng" {
        return Err(invalid);
    }
    let (bytes, width, height) =
        media::process_image(&bytes, max_dimension, limit).map_err(|_| invalid)?;
    Ok(media::Upload::webp(bytes, Some((width, height))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, DynamicImage, ImageFormat};
    use std::io::Cursor;

    fn animated_gif(frames: usize) -> Vec<u8> {
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif)
            .encode_frames(std::iter::repeat_n(
                image::Frame::new(image::RgbaImage::new(8, 2)),
                frames,
            ))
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
            assert!(sanitize(bytes.to_vec(), mime, mime, 256, 4096).is_err());
        }
    }

    #[test]
    fn m4v_alias_requires_mp4_boxes_and_serves_as_mp4() {
        let m4v = b"\0\0\0\x14ftypM4V \0\0\0\x01isom\0\0\0\x09moovx\0\0\0\x09mdatx";
        for (declared, http) in [("video/mp4", "video/x-m4v"), ("video/x-m4v", "video/mp4")] {
            let upload = sanitize(m4v.to_vec(), declared, http, 256, 4096).unwrap();
            assert_eq!(upload.mime, "video/mp4");
            assert_eq!(upload.bytes, m4v);
        }
        assert!(sanitize(m4v[..20].to_vec(), "video/x-m4v", "video/x-m4v", 256, 4096).is_err());
        assert!(sanitize(m4v.to_vec(), "video/x-m4v", "image/png", 256, 4096).is_err());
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
        let upload = sanitize(gif, "image/gif", "image/gif", 256, 1 << 20).unwrap();
        assert_eq!(upload.mime, "image/webp");
        assert_eq!(upload.dimensions, Some((8, 2)));
        assert!(
            !upload.bytes.windows(6).any(|w| w == b"spied!"),
            "the peer's comment chunk survived the re-encode"
        );
        let decoded = image::codecs::webp::WebPDecoder::new(Cursor::new(&upload.bytes))
            .unwrap()
            .into_frames()
            .count();
        assert_eq!(decoded, 3, "every frame survives the re-encode");
    }

    #[test]
    fn stills_re_encode_and_apng_must_actually_animate() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(400, 200)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let upload = sanitize(
            png.get_ref().clone(),
            "image/png",
            "image/png",
            100,
            1 << 20,
        )
        .unwrap();
        assert_eq!(upload.mime, "image/webp");
        assert_eq!(upload.dimensions, Some((100, 50)));
        assert_eq!(
            sanitize(png.into_inner(), "image/apng", "", 256, 1 << 20).err(),
            Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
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
        let upload = sanitize(png, "image/apng", "image/png", 256, 4096).unwrap();
        assert_eq!(upload.mime, "image/webp");
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(upload.bytes)).unwrap();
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

    #[test]
    fn image_sanitizer_rejects_av_and_oversized_re_encodes() {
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
        let noise = image::RgbaImage::from_fn(200, 200, |x, y| {
            image::Rgba([(x * 7 + y * 13) as u8, (x * 31) as u8, (y * 17) as u8, 255])
        });
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(noise)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        // No WebP of this image fits a 64-byte budget.
        assert_eq!(
            sanitize_image(png.into_inner(), "image/png", "", 256, 64).err(),
            Some(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
        // The same cap refuses an oversized animation re-encode, not only stills.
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
        let upload = sanitize(ogg.clone(), "audio/*", "audio/ogg", 256, 4096).unwrap();
        assert_eq!(upload.mime, "audio/ogg");
        assert_eq!(upload.bytes, ogg);
        // Over the byte budget it is refused rather than stored oversized.
        assert!(sanitize(ogg, "audio/*", "audio/ogg", 256, 8).is_err());
    }
}
