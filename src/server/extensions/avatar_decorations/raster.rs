use super::{Preset, StatusCode};
use crate::server::media;
use image::{ImageFormat, Pixel, Rgba, RgbaImage};
use std::{f64::consts::TAU, io::Cursor, sync::LazyLock};

pub(super) const SIDE: u32 = 256;
pub(super) const ENCODED_LIMIT: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub(super) struct Transform {
    pub turns: f64,
    pub flip: bool,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub opacity: f64,
}

pub(super) fn composite(
    canvas: &mut RgbaImage,
    source: &[u8],
    format: ImageFormat,
    transform: Transform,
) -> Result<(), StatusCode> {
    let invalid = StatusCode::UNSUPPORTED_MEDIA_TYPE;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(invalid);
    }
    let (w, h) = image::ImageReader::with_format(Cursor::new(source), format)
        .into_dimensions()
        .map_err(|_| invalid)?;
    if w == 0 || w != h || w > 2048 {
        return Err(invalid);
    }
    let source = media::decode_still_image(source).map_err(|_| invalid)?;
    let source = source
        .resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let midpoint = f64::from(SIDE) / 2.0;
    let (sin, cos) = (transform.turns * TAU).sin_cos();
    let shift_x = transform.x * f64::from(SIDE);
    let shift_y = transform.y * f64::from(SIDE);
    let flip = if transform.flip { -1.0 } else { 1.0 };
    for (x, y, target) in canvas.enumerate_pixels_mut() {
        let dx = (f64::from(x) + 0.5 - midpoint - shift_x) / transform.scale;
        let dy = (f64::from(y) + 0.5 - midpoint - shift_y) / transform.scale;
        let sx = midpoint + (cos * dx + sin * dy) * flip;
        let sy = midpoint - sin * dx + cos * dy;
        if (0.0..f64::from(SIDE)).contains(&sx) && (0.0..f64::from(SIDE)).contains(&sy) {
            let mut pixel = *source.get_pixel(sx as u32, sy as u32);
            pixel[3] = (f64::from(pixel[3]) * transform.opacity).round() as u8;
            target.blend(&pixel);
        }
    }
    Ok(())
}

pub(super) fn encode(canvas: RgbaImage) -> Result<Vec<u8>, StatusCode> {
    let mut bytes = Cursor::new(Vec::new());
    canvas
        .write_to(&mut bytes, ImageFormat::WebP)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let bytes = bytes.into_inner();
    if bytes.len() > ENCODED_LIMIT {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(bytes)
}

pub(super) fn preset(preset: Preset) -> Result<&'static [u8], StatusCode> {
    static GOLD: LazyLock<Result<Vec<u8>, StatusCode>> = LazyLock::new(|| ring([238, 177, 49]));
    static MINT: LazyLock<Result<Vec<u8>, StatusCode>> = LazyLock::new(|| ring([37, 189, 140]));
    match preset {
        Preset::GoldRing => &*GOLD,
        Preset::MintRing => &*MINT,
    }
    .as_deref()
    .map_err(|status| *status)
}

fn ring(color: [u8; 3]) -> Result<Vec<u8>, StatusCode> {
    let center = f64::from(SIDE) / 2.0;
    let pixels = RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let radius = (f64::from(x) + 0.5 - center).hypot(f64::from(y) + 0.5 - center);
        let outline = (4.5 - (radius - center / 2.0).abs()).clamp(0.0, 1.0);
        Rgba([
            color[0],
            color[1],
            color[2],
            (255.0 * outline).round() as u8,
        ])
    });
    encode(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_offset_half_alpha_keeps_the_avatar_area_transparent_elsewhere() {
        let mut layer = RgbaImage::new(SIDE, SIDE);
        layer.put_pixel(160, 128, Rgba([210, 130, 40, 255]));
        let mut canvas = RgbaImage::new(SIDE, SIDE);
        composite(
            &mut canvas,
            &encode(layer).unwrap(),
            ImageFormat::WebP,
            Transform {
                turns: 0.0,
                flip: true,
                x: 0.125,
                y: 0.0,
                scale: 1.0,
                opacity: 0.5,
            },
        )
        .unwrap();
        assert!((126..=129).contains(&canvas.get_pixel(127, 128)[3]));
        assert_eq!(canvas.get_pixel(160, 128)[3], 0);
    }
}
