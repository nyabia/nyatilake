use super::geometry::Size;

pub(super) struct Header {
    pub size: Size,
    pub animated: bool,
}

impl Header {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            png(bytes)
        } else if bytes.starts_with(b"\xff\xd8") {
            jpeg(&bytes[2..])
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            gif(bytes)
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
            webp(bytes.get(12..)?)
        } else {
            None
        }
    }
}

fn png(bytes: &[u8]) -> Option<Header> {
    if bytes.get(8..16)? != b"\0\0\0\x0dIHDR" {
        return None;
    }
    let size = Size::new(be32(bytes.get(16..20)?), be32(bytes.get(20..24)?));
    let mut chunks = bytes.get(33..)?;
    let mut animated = false;
    loop {
        match chunks.get(4..8)? {
            b"acTL" => animated = true,
            b"IDAT" => return Some(Header { size, animated }),
            _ => (),
        }
        let len = (be32(chunks.get(..4)?) as usize).checked_add(12)?;
        chunks = chunks.get(len..)?;
    }
}

fn jpeg(mut bytes: &[u8]) -> Option<Header> {
    loop {
        bytes = bytes.strip_prefix(&[0xff])?;
        while let Some(next) = bytes.strip_prefix(&[0xff]) {
            bytes = next;
        }
        let (&marker, rest) = bytes.split_first()?;
        match marker {
            // SOF: skip precision and read height then width.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let size = Size::new(be16(rest.get(5..7)?), be16(rest.get(3..5)?));
                return Some(Header {
                    size,
                    animated: false,
                });
            }
            0xda | 0xd9 => return None,
            0x01 | 0xd0..=0xd7 => bytes = rest,
            _ => {
                let len = be16(rest.get(..2)?) as usize;
                if len < 2 {
                    return None;
                }
                bytes = rest.get(len..)?;
            }
        }
    }
}

fn gif(bytes: &[u8]) -> Option<Header> {
    let size = Size::new(le16(bytes.get(6..8)?), le16(bytes.get(8..10)?));
    let mut blocks = bytes.get(13 + gif_colors(*bytes.get(10)?)..)?;
    let mut frames = 0;
    loop {
        let (&kind, rest) = blocks.split_first()?;
        blocks = match kind {
            0x3b => {
                return (frames > 0).then_some(Header {
                    size,
                    animated: frames > 1,
                })
            }
            0x21 => gif_subblocks(rest.get(1..)?)?,
            0x2c => {
                let right = le16(rest.get(..2)?) + le16(rest.get(4..6)?);
                let bottom = le16(rest.get(2..4)?) + le16(rest.get(6..8)?);
                if right > size.w || bottom > size.h {
                    return None;
                }
                frames += 1;
                gif_subblocks(rest.get(10 + gif_colors(*rest.get(8)?)..)?)?
            }
            _ => return None,
        };
    }
}

fn gif_colors(flags: u8) -> usize {
    if flags & 0x80 != 0 {
        3 * (2 << (flags & 7))
    } else {
        0
    }
}

fn gif_subblocks(mut bytes: &[u8]) -> Option<&[u8]> {
    loop {
        let (&len, rest) = bytes.split_first()?;
        if len == 0 {
            return Some(rest);
        }
        bytes = rest.get(usize::from(len)..)?;
    }
}

fn webp(bytes: &[u8]) -> Option<Header> {
    let payload = bytes.get(8..)?;
    let size = match bytes.get(..4)? {
        b"VP8X" => {
            let animated = payload.first()? & 0x02 != 0;
            let size = Size::new(le24(payload.get(4..7)?) + 1, le24(payload.get(7..10)?) + 1);
            return Some(Header { size, animated });
        }
        b"VP8L" if payload.first()? == &0x2f => {
            let bits = u32::from_le_bytes(payload.get(1..5)?.try_into().ok()?);
            Size::new((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8 " if payload.get(3..6)? == b"\x9d\x01\x2a" => Size::new(
            le16(payload.get(6..8)?) & 0x3fff,
            le16(payload.get(8..10)?) & 0x3fff,
        ),
        _ => return None,
    };
    Some(Header {
        size,
        animated: false,
    })
}

fn be16(bytes: &[u8]) -> u32 {
    u32::from(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn le16(bytes: &[u8]) -> u32 {
    u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn le24(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_animation_marker_is_not_confused_with_an_ancillary_payload() {
        let mut base =
            b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x78\0\0\0\x50\x08\x06\0\0\0HASH".to_vec();
        base.extend_from_slice(b"\0\0\0\x04tEXtacTLHASH");
        let mut still = base.clone();
        still.extend_from_slice(b"\0\0\0\x20IDAT");
        let header = Header::read(&still).unwrap();
        assert_eq!(header.size, Size::new(120, 80));
        assert!(!header.animated);
        base.extend_from_slice(b"\0\0\0\x08acTL\0\0\0\x02\0\0\0\0HASH\0\0\0\x20IDAT");
        assert!(Header::read(&base).unwrap().animated);
    }

    #[test]
    fn webp_uses_the_extended_canvas_and_animation_flag() {
        let input = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0\x7f\0\0\x3f\0\0";
        let header = Header::read(input).unwrap();
        assert_eq!(header.size, Size::new(128, 64));
        assert!(header.animated);
    }

    #[test]
    fn gif_counts_image_blocks_not_extensions() {
        let mut input = b"GIF89a\x01\0\x01\0\0\0\0\x21\xfe\x01\x2c\0".to_vec();
        let frame = b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0";
        input.extend_from_slice(frame);
        input.push(0x3b);
        assert!(!Header::read(&input).unwrap().animated);
        input.pop();
        input.extend_from_slice(frame);
        input.push(0x3b);
        assert!(Header::read(&input).unwrap().animated);
    }
}
