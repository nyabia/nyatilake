use super::{fit, ANIMATION_ATTEMPTS, SHRINK_DEN, SHRINK_NUM};
use crate::server::media::Upload;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat};
use std::{io::Cursor, time::Duration};

const MAX_FRAMES: usize = 600;
const MAX_FRAME_PIXELS: u64 = 32_000_000;
const MAX_TOTAL_PIXELS: u64 = 64_000_000;

#[derive(Debug)]
pub(in crate::server) enum Error {
    Invalid,
    Bounds,
    Output,
}

pub(super) enum Source<'a> {
    Still(Box<dyn ImageDecoder + 'a>),
    Animated(Animation<'a>),
}

pub(super) struct Animation<'a> {
    bytes: &'a [u8],
    format: ImageFormat,
    limits: image::Limits,
    dimensions: (u32, u32),
    loops: u16,
    frames: image::Frames<'a>,
}

pub(super) fn decode(
    bytes: &[u8],
    format: ImageFormat,
    limits: image::Limits,
) -> Result<Source<'_>, Error> {
    let cursor = Cursor::new(bytes);
    let (dimensions, loops, frames) = match format {
        ImageFormat::Gif => {
            let mut decoder =
                image::codecs::gif::GifDecoder::new(cursor).map_err(|_| Error::Invalid)?;
            decoder
                .set_limits(limits.clone())
                .map_err(|_| Error::Bounds)?;
            (
                decoder.dimensions(),
                decoder.loop_count(),
                decoder.into_frames(),
            )
        }
        ImageFormat::Png => {
            let decoder = image::codecs::png::PngDecoder::with_limits(cursor, limits.clone())
                .map_err(|_| Error::Invalid)?;
            if !decoder.is_apng().map_err(|_| Error::Invalid)? {
                return Ok(Source::Still(Box::new(decoder)));
            }
            let dimensions = decoder.dimensions();
            let apng = decoder.apng().map_err(|_| Error::Invalid)?;
            (dimensions, apng.loop_count(), apng.into_frames())
        }
        ImageFormat::WebP => {
            let mut decoder =
                image::codecs::webp::WebPDecoder::new(cursor).map_err(|_| Error::Invalid)?;
            decoder
                .set_limits(limits.clone())
                .map_err(|_| Error::Bounds)?;
            if !decoder.has_animation() {
                return Ok(Source::Still(Box::new(decoder)));
            }
            (
                decoder.dimensions(),
                decoder.loop_count(),
                decoder.into_frames(),
            )
        }
        ImageFormat::Jpeg => {
            let mut decoder =
                image::codecs::jpeg::JpegDecoder::new(cursor).map_err(|_| Error::Invalid)?;
            decoder.set_limits(limits).map_err(|_| Error::Invalid)?;
            return Ok(Source::Still(Box::new(decoder)));
        }
        _ => return Err(Error::Invalid),
    };

    let pixels = u64::from(dimensions.0) * u64::from(dimensions.1);
    if pixels == 0 || pixels > MAX_FRAME_PIXELS {
        return Err(Error::Bounds);
    }
    let loops = match loops {
        image::metadata::LoopCount::Infinite => 0,
        image::metadata::LoopCount::Finite(count) => {
            u16::try_from(count.get()).map_err(|_| Error::Invalid)?
        }
    };
    Ok(Source::Animated(Animation {
        bytes,
        format,
        limits,
        dimensions,
        loops,
        frames,
    }))
}

pub(super) fn decode_animation(
    bytes: &[u8],
    format: ImageFormat,
    bounds: image::Limits,
) -> Result<Animation<'_>, Error> {
    match decode(bytes, format, bounds)? {
        Source::Animated(animation) => Ok(animation),
        Source::Still(_) => Err(Error::Invalid),
    }
}

pub(super) fn first_frame(
    bytes: &[u8],
    format: ImageFormat,
    bounds: image::Limits,
) -> Result<DynamicImage, Error> {
    let mut animation = decode_animation(bytes, format, bounds)?;
    let frame = animation
        .frames
        .next()
        .ok_or(Error::Invalid)?
        .map_err(|_| Error::Invalid)?;
    Ok(DynamicImage::ImageRgba8(frame.into_buffer()))
}

fn u24(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes()[..3]);
}

fn encode(animation: Animation<'_>, edge: u32, byte_cap: usize) -> Result<Upload, Error> {
    let Animation {
        dimensions: (source_w, source_h),
        loops,
        frames,
        ..
    } = animation;
    let pixels = u64::from(source_w) * u64::from(source_h);
    let (width, height) = fit(source_w, source_h, edge, MAX_FRAME_PIXELS);
    let mut output = Vec::new();
    output.extend_from_slice(b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0");
    u24(&mut output, width - 1);
    u24(&mut output, height - 1);
    output.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0");
    output.extend_from_slice(&loops.to_le_bytes());
    let mut count = 0usize;
    let mut elapsed = Duration::ZERO;
    let mut written_ms = 0;
    for frame in frames {
        count += 1;
        if count > MAX_FRAMES || pixels * count as u64 > MAX_TOTAL_PIXELS {
            return Err(Error::Bounds);
        }
        let frame = frame.map_err(|_| Error::Invalid)?;
        // Round frame boundaries, not each APNG delay (e.g. 24 fps).
        elapsed += Duration::from(frame.delay());
        let end_ms = (elapsed.as_micros() + 500) / 1000;
        let duration = end_ms - written_ms;
        written_ms = end_ms;
        if duration > 0x00ff_ffff {
            return Err(Error::Invalid);
        }
        let buffer = frame.into_buffer();
        let buffer = if (width, height) == (source_w, source_h) {
            buffer
        } else {
            image::imageops::resize(
                &buffer,
                width,
                height,
                image::imageops::FilterType::Triangle,
            )
        };
        let mut still = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(buffer)
            .write_to(&mut still, ImageFormat::WebP)
            .map_err(|_| Error::Invalid)?;
        let still = still.into_inner();
        if still.get(12..16) != Some(b"VP8L") {
            return Err(Error::Invalid);
        }
        let chunks = &still[12..];
        let frame_size = 16usize.checked_add(chunks.len()).ok_or(Error::Output)?;
        if output
            .len()
            .checked_add(8 + frame_size)
            .is_none_or(|n| n > byte_cap || n > u32::MAX as usize)
        {
            return Err(Error::Output);
        }
        output.extend_from_slice(b"ANMF");
        output.extend_from_slice(&(frame_size as u32).to_le_bytes());
        output.extend_from_slice(&[0; 6]);
        u24(&mut output, width - 1);
        u24(&mut output, height - 1);
        u24(&mut output, duration as u32);
        output.push(2); // Replace the canvas: the decoder already composited the frame.
        output.extend_from_slice(chunks);
    }
    if count == 0 {
        return Err(Error::Invalid);
    }
    let size = u32::try_from(output.len() - 8).map_err(|_| Error::Output)?;
    output[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(Upload::webp(output, Some((width, height))))
}

impl Animation<'_> {
    pub(super) fn encode_capped(mut self, edge: u32, byte_cap: usize) -> Result<Upload, Error> {
        let (bytes, format, limits) = (self.bytes, self.format, self.limits.clone());
        let mut edge = edge.min(self.dimensions.0.max(self.dimensions.1)).max(1);
        for attempt in 1..=ANIMATION_ATTEMPTS {
            match encode(self, edge, byte_cap) {
                Err(Error::Output) => {}
                result => return result,
            }

            let next = (edge.saturating_mul(SHRINK_NUM) / SHRINK_DEN).max(1);
            if next == edge || attempt == ANIMATION_ATTEMPTS {
                break;
            }
            edge = next;
            self = decode_animation(bytes, format, limits.clone())?;
        }
        Err(Error::Output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::media::note_attachment::{process_note_attachment, NoteAttachmentQuality};
    use clap::Parser;
    use image::{Rgba, RgbaImage};

    fn fixture(loops: u16) -> Vec<u8> {
        let mut bytes =
            b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0\x01\0\0\x01\0\0ANIM\x06\0\0\0\0\0\0\0"
                .to_vec();
        bytes.extend_from_slice(&loops.to_le_bytes());
        for (color, duration) in [([200, 40, 80, 128], 120u32), ([10, 180, 30, 96], 270u32)] {
            let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 2, Rgba(color)));
            let mut still = Cursor::new(Vec::new());
            image.write_to(&mut still, ImageFormat::WebP).unwrap();
            let still = still.into_inner();
            bytes.extend_from_slice(b"ANMF");
            bytes.extend_from_slice(&((16 + still.len() - 12) as u32).to_le_bytes());
            bytes.extend_from_slice(&[0; 6]);
            bytes.extend_from_slice(&[1, 0, 0, 1, 0, 0]);
            u24(&mut bytes, duration);
            bytes.push(2);
            bytes.extend_from_slice(&still[12..]);
        }
        bytes.extend_from_slice(b"JUNK\x04\0\0\0test");
        let length = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    #[test]
    fn animated_webp_preserves_frames_timing_alpha_and_loop_without_metadata() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        for loops in [0, 3] {
            let result =
                process_note_attachment(fixture(loops), NoteAttachmentQuality::Standard).unwrap();
            assert_eq!(result.viewer.mime, "image/webp");
            assert_eq!(result.viewer.dimensions, Some((2, 2)));
            // A small, already sanitized animation is its own timeline preview.
            assert!(result.preview.is_none());
            // Force the separate preview path without a large input fixture.
            let bounds = super::super::ImageSource::Local.decode_limits();
            let frame = first_frame(&result.viewer.bytes, ImageFormat::WebP, bounds).unwrap();
            let limited = super::super::process_image(
                &result.viewer.bytes,
                ImageFormat::WebP,
                super::super::viewer_limits(NoteAttachmentQuality::Standard, 1024 * 1024),
                1,
                4096,
                super::super::ImageSource::Local,
                true,
            )
            .unwrap();
            let preview = limited.preview.unwrap();
            assert_eq!(preview.dimensions, Some((1, 1)));
            let small = image::codecs::webp::WebPDecoder::new(Cursor::new(&preview.bytes)).unwrap();
            let preview_loops = match small.loop_count() {
                image::metadata::LoopCount::Infinite => 0,
                image::metadata::LoopCount::Finite(n) => n.get(),
            };
            assert_eq!(preview_loops, u32::from(loops));
            let small = small.into_frames().collect_frames().unwrap();
            assert_eq!(small.len(), 2);
            assert_eq!(small[0].delay().numer_denom_ms(), (120, 1));
            assert_eq!(small[1].delay().numer_denom_ms(), (270, 1));
            assert_eq!(
                small[0].buffer().get_pixel(0, 0),
                frame.to_rgba8().get_pixel(0, 0)
            );
            assert_ne!(small[0].buffer(), small[1].buffer());
            assert!(!result.viewer.bytes.windows(4).any(|part| part == b"JUNK"));
            let decoder =
                image::codecs::webp::WebPDecoder::new(Cursor::new(&result.viewer.bytes)).unwrap();
            match (loops, decoder.loop_count()) {
                (0, image::metadata::LoopCount::Infinite) => {}
                (3, image::metadata::LoopCount::Finite(count)) => assert_eq!(count.get(), 3),
                _ => panic!("loop count changed"),
            }
            let frames = decoder.into_frames().collect_frames().unwrap();
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].delay().numer_denom_ms(), (120, 1));
            assert_eq!(frames[1].delay().numer_denom_ms(), (270, 1));
            assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [200, 40, 80, 128]);
            assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [10, 180, 30, 96]);
        }
    }
}
