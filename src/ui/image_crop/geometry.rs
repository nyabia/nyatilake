//! Source space is the oriented bitmap: top-left origin, integer half-open boxes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Size {
    pub w: u32,
    pub h: u32,
}

impl Size {
    pub const fn new(w: u32, h: u32) -> Self {
        Self { w, h }
    }

    pub fn fits(self, max_side: u32, max_pixels: u64) -> bool {
        self.w > 0 && self.h > 0 && self.w.max(self.h) <= max_side && self.pixels() <= max_pixels
    }

    fn pixels(self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    pub fn scaled(self, factor: f64) -> Self {
        Self::new(
            (f64::from(self.w) * factor).round().max(1.0) as u32,
            (f64::from(self.h) * factor).round().max(1.0) as u32,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Aspect {
    Original,
    Fixed(Size),
    Free,
}

impl Aspect {
    pub fn available(self, source: Size) -> bool {
        match self {
            Self::Fixed(unit) => unit.w <= source.w && unit.h <= source.h,
            _ => true,
        }
    }

    fn zoomed(self, source: Size, free: Size, zoom: u32) -> Size {
        let factor = 100.0 / f64::from(zoom);
        match self {
            Self::Fixed(unit) => {
                let max = (source.w / unit.w).min(source.h / unit.h);
                let units = (f64::from(max) * factor).round().max(1.0) as u32;
                Size::new(unit.w * units, unit.h * units)
            }
            Self::Original => source.scaled(factor),
            Self::Free => free.scaled(factor),
        }
    }

    /// Budget PNG conservatively; the actual encoded Blob is checked separately.
    pub fn output(self, crop: Size, max_bytes: u64) -> Option<Size> {
        let pixels = (max_bytes.saturating_sub(4096) / 5).clamp(1, 4_000_000);
        if crop.fits(4096, pixels) {
            return Some(crop);
        }

        match self {
            Self::Fixed(unit) => {
                let by_area = ((pixels as f64 / unit.pixels() as f64).sqrt().floor()) as u32;
                let count = by_area.min(4096 / unit.w.max(unit.h));
                (count > 0).then(|| Size::new(unit.w * count, unit.h * count))
            }
            _ => {
                let factor = (pixels as f64 / crop.pixels() as f64).sqrt();
                let edge = 4096.0 / f64::from(crop.w.max(crop.h));
                let fit = factor.min(edge);
                // A rounded-up one-pixel edge must still respect the pixel budget.
                let budget = pixels as u32;
                let w = ((f64::from(crop.w) * fit) as u32).clamp(1, budget);
                let h = ((f64::from(crop.h) * fit) as u32).clamp(1, budget / w);
                Some(Size::new(w, h))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: u32,
    pub y: u32,
    pub size: Size,
}

impl Rect {
    pub fn center(self) -> Point {
        Point {
            x: f64::from(self.x) + f64::from(self.size.w) / 2.0,
            y: f64::from(self.y) + f64::from(self.size.h) / 2.0,
        }
    }

    pub fn contains(self, point: Point) -> bool {
        point.x >= f64::from(self.x)
            && point.x < f64::from(self.x + self.size.w)
            && point.y >= f64::from(self.y)
            && point.y < f64::from(self.y + self.size.h)
    }

    pub fn percentages(self, source: Size) -> [f64; 4] {
        let x = 100.0 / f64::from(source.w);
        let y = 100.0 / f64::from(source.h);
        [
            f64::from(self.x) * x,
            f64::from(self.y) * y,
            f64::from(self.size.w) * x,
            f64::from(self.size.h) * y,
        ]
    }
}

#[derive(Clone, Copy)]
pub(super) struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    /// Viewport pixels are relative to the current DOM bounds, never screen or device pixels.
    pub fn in_source(self, origin: Self, css_width: f64, css_height: f64, source: Size) -> Self {
        Self {
            x: (self.x - origin.x) * f64::from(source.w) / css_width,
            y: (self.y - origin.y) * f64::from(source.h) / css_height,
        }
    }
}

pub(super) const MIN_ZOOM: u32 = 100;
pub(super) const MAX_ZOOM: u32 = 800;

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub aspect: Aspect,
    pub zoom: u32,
    pub rect: Rect,
    source: Size,
    free: Size,
}

impl Selection {
    pub fn new(source: Size, aspect: Aspect) -> Self {
        let mut selection = Self {
            aspect,
            zoom: MIN_ZOOM,
            rect: Rect {
                x: 0,
                y: 0,
                size: source,
            },
            source,
            free: source,
        };
        selection.resize();
        selection
    }

    pub fn set_aspect(&mut self, aspect: Aspect) {
        self.aspect = aspect;
        self.zoom = MIN_ZOOM;
        self.free = self.rect.size;
        self.resize();
    }

    pub fn set_zoom(&mut self, zoom: u32) {
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.resize();
    }

    pub fn set_free_size(&mut self, size: Size) {
        self.free = Size::new(
            size.w.clamp(1, self.source.w),
            size.h.clamp(1, self.source.h),
        );
        self.zoom = MIN_ZOOM;
        self.resize();
    }

    pub fn resize_free_to(&mut self, corner: Point) {
        let right = (corner.x.round() as u32).clamp(self.rect.x + 1, self.source.w);
        let bottom = (corner.y.round() as u32).clamp(self.rect.y + 1, self.source.h);
        self.free = Size::new(right - self.rect.x, bottom - self.rect.y);
        self.zoom = MIN_ZOOM;
        self.rect.size = self.free;
    }

    fn resize(&mut self) {
        let center = self.rect.center();
        self.rect.size = self.aspect.zoomed(self.source, self.free, self.zoom);
        self.center_at(center);
    }

    pub fn center_at(&mut self, point: Point) {
        let size = self.rect.size;
        let left = point.x - f64::from(size.w) / 2.0;
        let top = point.y - f64::from(size.h) / 2.0;
        self.rect.x = left.round().clamp(0.0, f64::from(self.source.w - size.w)) as u32;
        self.rect.y = top.round().clamp(0.0, f64::from(self.source.h - size.h)) as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_to_the_same_visible_point_is_independent_of_stage_scaling() {
        let source = Size::new(1200, 800);
        let mut crop = Selection::new(source, Aspect::Fixed(Size::new(1, 1)));
        crop.set_zoom(200);
        for (left, top, w, h) in [(40.0, 70.0, 600.0, 400.0), (300.0, 6.0, 330.0, 215.0)] {
            let pointer = Point {
                x: left + w * 0.25,
                y: top + h * 0.75,
            };
            crop.center_at(pointer.in_source(Point { x: left, y: top }, w, h, source));
            assert_eq!(
                crop.rect,
                Rect {
                    x: 100,
                    y: 400,
                    size: Size::new(400, 400)
                }
            );
            let [x, y, w, h] = crop.rect.percentages(source);
            assert!((x - 100.0 / 12.0).abs() < 1e-10);
            assert!((w - 100.0 / 3.0).abs() < 1e-10);
            assert_eq!((y, h), (50.0, 50.0));
        }
        assert!(crop.rect.contains(Point { x: 100.0, y: 400.0 }));
        assert!(!crop.rect.contains(Point { x: 500.0, y: 799.0 }));
        assert!(!crop.rect.contains(Point { x: 499.0, y: 800.0 }));
    }

    #[test]
    fn preset_crop_and_export_keep_exact_ratio_at_the_edges() {
        let source = Size::new(4033, 3023);
        let banner = Aspect::Fixed(Size::new(3, 1));
        assert!(!banner.available(Size::new(2, 100)));
        let mut crop = Selection::new(source, Aspect::Original);
        crop.set_aspect(banner);
        crop.center_at(Point {
            x: 5000.0,
            y: 5000.0,
        });
        assert_eq!(
            crop.rect,
            Rect {
                x: 1,
                y: 1679,
                size: Size::new(4032, 1344)
            }
        );
        let out = banner.output(crop.rect.size, 12_000_000).unwrap();
        assert_eq!(out.w, 3 * out.h);
        assert!(out.fits(4096, 2_399_180));
    }

    #[test]
    fn free_crop_keeps_independent_edges_and_budget_for_a_thin_strip() {
        let source = Size::new(8192, 803);
        let mut crop = Selection::new(source, Aspect::Original);
        crop.set_aspect(Aspect::Free);
        crop.set_free_size(Size::new(7133, 1));
        crop.center_at(Point {
            x: 8000.0,
            y: 801.5,
        });
        assert_eq!(
            crop.rect,
            Rect {
                x: 1059,
                y: 801,
                size: Size::new(7133, 1)
            }
        );
        assert_eq!(
            Aspect::Free.output(crop.rect.size, 4596),
            Some(Size::new(100, 1))
        );
        crop.resize_free_to(Point {
            x: 2000.0,
            y: 900.0,
        });
        assert_eq!(
            crop.rect,
            Rect {
                x: 1059,
                y: 801,
                size: Size::new(941, 2)
            }
        );
        crop.resize_free_to(Point { x: 0.0, y: 0.0 });
        assert_eq!(
            crop.rect,
            Rect {
                x: 1059,
                y: 801,
                size: Size::new(1, 1)
            }
        );
    }
}
