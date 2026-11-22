use crate::server::{media, original_media};
use dioxus::server::axum::http::StatusCode;

pub(super) fn normalized(mime: &str) -> &str {
    match mime {
        "audio/opus" | "application/ogg" => "audio/ogg",
        "audio/mp3" => "audio/mpeg",
        "application/x-matroska" | "video/matroska" => "video/x-matroska",
        other => other,
    }
}

pub(super) fn accept(declared: &str) -> &'static str {
    let mime = normalized(declared);
    if mime.starts_with("audio/") {
        "audio/ogg,audio/opus,audio/mpeg,audio/mp3,application/ogg"
    } else if mime.starts_with("video/") {
        "video/mp4,video/quicktime,video/webm,video/x-matroska,video/matroska,application/x-matroska"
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

pub(super) fn validate(
    bytes: Vec<u8>,
    declared: &str,
    http: &str,
    max_dimension: u32,
    limit: usize,
) -> Result<media::Upload, StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    let head = &bytes[..bytes.len().min(128)];
    let actual = if let Some(mime) = original_media::audiovisual_type(head) {
        if !container(mime, &bytes) {
            return Err(invalid);
        }
        mime
    } else {
        image::guess_format(head)
            .map_err(|_| invalid)?
            .to_mime_type()
    };
    if !matches(declared, actual)
        || (!http.is_empty() && http != "application/octet-stream" && !matches(http, actual))
    {
        return Err(invalid);
    }
    let upload = media::process_upload(bytes, max_dimension, limit).map_err(|_| invalid)?;
    if declared == "image/apng" && upload.mime != "image/apng" {
        return Err(invalid);
    }
    Ok(upload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_alone_does_not_establish_playable_media() {
        for (mime, bytes) in [
            ("video/mp4", b"\x00\x00\x00\x18ftypisom".as_slice()),
            ("video/webm", b"\x1a\x45\xdf\xa3webm"),
            ("audio/ogg", b"OggS\x00"),
            ("audio/mpeg", b"ID3"),
        ] {
            assert!(validate(bytes.to_vec(), mime, mime, 256, 4096).is_err());
        }
    }
}
