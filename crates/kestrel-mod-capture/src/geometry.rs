//! Pure geometry: drag rectangles, point → pixel mapping, fitting, arrow heads, labels.
//! Everything here is unit-tested and free of GPUI/OS types.

use kestrel_platform::capture::{NormRect, PixelRect};

/// Rectangle in floating-point units (points or pixels): x, y, w, h, top-left origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Normalized rectangle spanned by two drag points, clamped to `0..bounds`.
    pub fn from_drag(a: (f32, f32), b: (f32, f32), bounds: (f32, f32)) -> Self {
        let cx = |v: f32| v.clamp(0., bounds.0);
        let cy = |v: f32| v.clamp(0., bounds.1);
        let (x0, x1) = (cx(a.0.min(b.0)), cx(a.0.max(b.0)));
        let (y0, y1) = (cy(a.1.min(b.1)), cy(a.1.max(b.1)));
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// True when the drag was too small to mean a rectangle (a click).
    pub fn is_click(&self, min: f32) -> bool {
        self.w < min || self.h < min
    }

    pub fn scaled(&self, k: f32) -> Self {
        Self::new(self.x * k, self.y * k, self.w * k, self.h * k)
    }

    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }

    /// Whole pixels covering this rectangle (rounded outward), clamped to the image.
    pub fn pixels(self, img_w: u32, img_h: u32) -> PixelRect {
        let x0 = self.x.floor().max(0.) as u32;
        let y0 = self.y.floor().max(0.) as u32;
        let x1 = ((self.x + self.w).ceil().max(0.) as u32).min(img_w);
        let y1 = ((self.y + self.h).ceil().max(0.) as u32).min(img_h);
        PixelRect {
            x: x0.min(img_w),
            y: y0.min(img_h),
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }

    pub fn from_pixels(r: PixelRect) -> Self {
        Self::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
    }
}

/// Map a selection made on a display (points, display-local) to the frozen image of that
/// display. `display_pts` is the display size in points; the image may be any pixel size
/// (2× on Retina, 1× on external monitors), so the factor is computed per axis.
pub fn selection_to_pixels(
    sel: Rect,
    display_pts: (f32, f32),
    img_w: u32,
    img_h: u32,
) -> PixelRect {
    let kx = img_w as f32 / display_pts.0.max(1.);
    let ky = img_h as f32 / display_pts.1.max(1.);
    Rect::new(sel.x * kx, sel.y * ky, sel.w * kx, sel.h * ky).pixels(img_w, img_h)
}

/// Normalized (0..1, top-left) Vision box → pixel rectangle, grown by `inflate` pixels.
pub fn norm_to_pixels(n: NormRect, img_w: u32, img_h: u32, inflate: f32) -> PixelRect {
    let (w, h) = (img_w as f32, img_h as f32);
    Rect::new(
        n.x * w - inflate,
        n.y * h - inflate,
        n.w * w + 2. * inflate,
        n.h * h + 2. * inflate,
    )
    .pixels(img_w, img_h)
}

/// Largest zoom ≤ 1 that fits `content` into `avail` (both in points).
pub fn fit(content: (f32, f32), avail: (f32, f32)) -> f32 {
    if content.0 <= 0. || content.1 <= 0. {
        return 1.;
    }
    (avail.0 / content.0)
        .min(avail.1 / content.1)
        .clamp(0.05, 1.)
}

/// Arrow made of a shaft (from → returned `shaft_end`) and a filled triangular head whose
/// tip is `to`. `width` is the stroke width; the head scales with it.
pub fn arrow(from: (f32, f32), to: (f32, f32), width: f32) -> ((f32, f32), [(f32, f32); 3]) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt().max(0.001);
    let (ux, uy) = (dx / len, dy / len);
    let head_len = (width * 4.5).min(len);
    let half = width * 2.5;
    let base = (to.0 - ux * head_len, to.1 - uy * head_len);
    let left = (base.0 - uy * half, base.1 + ux * half);
    let right = (base.0 + uy * half, base.1 - ux * half);
    // Stop the shaft inside the head so the round cap does not poke out of the tip.
    let shaft_end = (to.0 - ux * head_len * 0.6, to.1 - uy * head_len * 0.6);
    (shaft_end, [to, left, right])
}

/// "1280×720".
pub fn size_label(w: u32, h: u32) -> String {
    format!("{w}×{h}")
}

/// "240 KB" / "1.9 MB".
pub fn bytes_label(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Copy a pixel rectangle out of a tightly packed BGRA buffer of width `src_w`.
pub fn crop_bgra(src: &[u8], src_w: u32, r: PixelRect) -> Vec<u8> {
    let stride = src_w as usize * 4;
    let mut out = Vec::with_capacity(r.w as usize * r.h as usize * 4);
    for y in r.y..r.y + r.h {
        let start = y as usize * stride + r.x as usize * 4;
        out.extend_from_slice(&src[start..start + r.w as usize * 4]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_rect_normalizes_and_clamps() {
        let r = Rect::from_drag((300., 200.), (100., 50.), (1440., 900.));
        assert_eq!(r, Rect::new(100., 50., 200., 150.));
        let r = Rect::from_drag((-20., 880.), (40., 950.), (1440., 900.));
        assert_eq!(r, Rect::new(0., 880., 40., 20.));
        assert!(Rect::from_drag((5., 5.), (7., 30.), (100., 100.)).is_click(4.));
        assert!(!Rect::from_drag((5., 5.), (17., 30.), (100., 100.)).is_click(4.));
    }

    #[test]
    fn selection_maps_per_display_scale() {
        // Built-in Retina: 1470×956 pt, 2940×1912 px.
        let sel = Rect::new(10.5, 20., 100., 50.25);
        let px = selection_to_pixels(sel, (1470., 956.), 2940, 1912);
        assert_eq!(
            px,
            PixelRect {
                x: 21,
                y: 40,
                w: 200,
                h: 101
            }
        );
        // External 1× monitor: same points → same pixels.
        let px = selection_to_pixels(Rect::new(10., 20., 100., 50.), (1920., 1080.), 1920, 1080);
        assert_eq!(
            px,
            PixelRect {
                x: 10,
                y: 20,
                w: 100,
                h: 50
            }
        );
        // A selection running off the display is clamped to the image.
        let px = selection_to_pixels(
            Rect::new(1400., 900., 200., 200.),
            (1470., 956.),
            2940,
            1912,
        );
        assert_eq!((px.x + px.w, px.y + px.h), (2940, 1912));
    }

    #[test]
    fn vision_boxes_map_to_pixels() {
        let n = NormRect {
            x: 0.5,
            y: 0.25,
            w: 0.25,
            h: 0.1,
        };
        assert_eq!(
            norm_to_pixels(n, 200, 100, 2.),
            PixelRect {
                x: 98,
                y: 23,
                w: 54,
                h: 14
            }
        );
    }

    #[test]
    fn fit_never_upscales() {
        assert_eq!(fit((100., 100.), (500., 500.)), 1.);
        assert_eq!(fit((1000., 500.), (500., 500.)), 0.5);
        assert_eq!(fit((500., 1000.), (500., 500.)), 0.5);
    }

    #[test]
    fn arrow_head_points_at_target() {
        let (shaft, head) = arrow((0., 0.), (100., 0.), 2.);
        assert_eq!(head[0], (100., 0.));
        assert!((head[1].0 - 91.).abs() < 0.01 && (head[1].1 - 5.).abs() < 0.01);
        assert!((head[2].1 + 5.).abs() < 0.01);
        assert!(shaft.0 < 100. && shaft.0 > 91.);
    }

    #[test]
    fn labels() {
        assert_eq!(size_label(1280, 720), "1280×720");
        assert_eq!(bytes_label(240 * 1024), "240 KB");
        assert_eq!(bytes_label(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn crop_slice() {
        let src: Vec<u8> = (0..4 * 4 * 4).map(|i| i as u8).collect();
        let out = crop_bgra(
            &src,
            4,
            PixelRect {
                x: 1,
                y: 2,
                w: 2,
                h: 1,
            },
        );
        assert_eq!(out, src[(2 * 16 + 4)..(2 * 16 + 12)].to_vec());
    }
}
