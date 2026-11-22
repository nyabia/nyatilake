use super::media;
use futures_util::StreamExt;
use openssl::hash::{Hasher, MessageDigest};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::{Component, Path},
};
use tokio::io::AsyncReadExt;

pub struct Original {
    file: File,
    pub mime: &'static str,
    pub dimensions: Option<(i32, i32)>,
    digest: Vec<u8>,
}

pub(super) fn audiovisual_type(h: &[u8]) -> Option<&'static str> {
    if h.get(4..8) == Some(b"ftyp") {
        return Some(if h.get(8..12) == Some(b"qt  ") {
            "video/quicktime"
        } else {
            "video/mp4"
        });
    }
    if matches!(h.get(4..8), Some(b"moov" | b"mdat" | b"wide")) {
        return Some("video/quicktime");
    }
    if h.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some(if h.windows(4).any(|w| w == b"webm") {
            "video/webm"
        } else {
            "video/x-matroska"
        });
    }
    if h.starts_with(b"OggS") {
        return Some("audio/ogg");
    }
    if h.starts_with(b"ID3")
        || (h.len() >= 4 && h[0] == 255 && h[1] & 0xe0 == 0xe0 && h[1] & 6 != 0 && h[2] >> 4 != 15)
    {
        return Some("audio/mpeg");
    }
    None
}

type Presentation = (&'static str, Option<(i32, i32)>);

fn presentation(file: &File, declared: &str) -> Result<Presentation, &'static str> {
    use std::io::Seek;
    let mut head = [0u8; 128];
    let mut reader = BufReader::new(file);
    let length = reader
        .read(&mut head)
        .map_err(|_| "missing_or_unreadable")?;
    let h = &head[..length];

    match declared {
        "image/png" | "image/apng" | "image/gif" | "image/jpeg" | "image/webp" => {
            let format = image::guess_format(h).map_err(|_| "mime_mismatch")?;
            if format.to_mime_type() != declared
                && !(declared == "image/apng" && format == image::ImageFormat::Png)
            {
                return Err("mime_mismatch");
            }
            reader.rewind().map_err(|_| "missing_or_unreadable")?;
            let (width, height) = image::ImageReader::with_format(reader, format)
                .into_dimensions()
                .map_err(|_| "invalid_image")?;
            if width == 0 || height == 0 {
                return Err("invalid_image");
            }
            let mime = if declared == "image/apng" {
                "image/apng"
            } else {
                format.to_mime_type()
            };
            Ok((
                mime,
                Some((
                    width.try_into().map_err(|_| "invalid_image")?,
                    height.try_into().map_err(|_| "invalid_image")?,
                )),
            ))
        }

        "video/mp4" | "video/quicktime" | "video/x-matroska" | "video/webm" | "audio/ogg"
        | "audio/opus" | "audio/mpeg" => {
            let mime = audiovisual_type(h).ok_or("mime_mismatch")?;
            if mime != declared && !(declared == "audio/opus" && mime == "audio/ogg") {
                return Err("mime_mismatch");
            }
            Ok((mime, None))
        }
        _ => Ok(("application/octet-stream", None)),
    }
}

impl Original {
    pub fn verify(
        root: &Path,
        key: &str,
        declared: &str,
        size: i64,
        md5: &str,
    ) -> Result<Self, &'static str> {
        use std::io::Seek;
        let key = Path::new(key);
        if key.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("invalid_key");
        }
        let path = root
            .join(key)
            .canonicalize()
            .map_err(|_| "missing_or_unreadable")?;
        if !path.starts_with(root) {
            return Err("invalid_key");
        }
        let mut file = File::open(path).map_err(|_| "missing_or_unreadable")?;
        let metadata = file.metadata().map_err(|_| "missing_or_unreadable")?;
        if !metadata.is_file() || size <= 0 || metadata.len() != size as u64 {
            return Err("size_mismatch");
        }
        let (mime, dimensions) = presentation(&file, declared)?;
        file.rewind().map_err(|_| "missing_or_unreadable")?;
        let mut digest = Hasher::new(MessageDigest::md5()).map_err(|_| "checksum_unavailable")?;
        let mut sha = Hasher::new(MessageDigest::sha256()).map_err(|_| "checksum_unavailable")?;
        let mut block = vec![0; 1024 * 1024];
        loop {
            let n = file.read(&mut block).map_err(|_| "missing_or_unreadable")?;
            if n == 0 {
                break;
            }
            digest
                .update(&block[..n])
                .map_err(|_| "checksum_unavailable")?;
            sha.update(&block[..n])
                .map_err(|_| "checksum_unavailable")?;
        }
        let hex: String = digest
            .finish()
            .map_err(|_| "checksum_unavailable")?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !hex.eq_ignore_ascii_case(md5) {
            return Err("checksum_mismatch");
        }
        file.rewind().map_err(|_| "missing_or_unreadable")?;
        Ok(Self {
            file,
            mime,
            dimensions,
            digest: sha.finish().map_err(|_| "checksum_unavailable")?.to_vec(),
        })
    }

    pub async fn store(self, key: &str) -> anyhow::Result<()> {
        let mut src = tokio::fs::File::from_std(self.file);
        let store = media::storage();
        let mut writer = store.writer(key).await?;
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let n = src.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            writer.write(buffer[..n].to_vec()).await?;
        }
        writer.close().await?;
        let mut dest = store.reader(key).await?.into_bytes_stream(..).await?;
        let mut hash = Hasher::new(MessageDigest::sha256())?;
        while let Some(chunk) = dest.next().await {
            hash.update(&chunk?)?;
        }
        anyhow::ensure!(
            hash.finish()?.as_ref() == self.digest,
            "Destination checksum mismatch"
        );
        Ok(())
    }
}
