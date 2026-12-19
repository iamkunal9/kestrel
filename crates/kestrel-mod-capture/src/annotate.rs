//! The annotation document: base image + an undoable list of operations, rendering of
//! redactions (CPU pixelate) and export (pixelate → crop → vector shapes via the platform).
//!
//! The base bitmap is never mutated, so every step stays undoable. It lives in one
//! buffer shared with the annotator's on-screen `RenderImage`; a second copy exists only
//! while redactions are shown, and pixels are materialised as a `CapturedImage` only for
//! export / OCR (ADR-0028, ADR-0044).

use crate::geometry::{Rect, arrow};
use gpui::RenderImage;
use kestrel_platform::PlatformError;
use kestrel_platform::capture::{CapturedImage, PixelRect, Rgba, Shape};
use kestrel_ui::theme::capture as tokens;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Arrow,
    Box,
    Redact,
    Crop,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Arrow, Tool::Box, Tool::Redact, Tool::Crop];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Arrow => "Arrow",
            Tool::Box => "Box",
            Tool::Redact => "Redact",
            Tool::Crop => "Crop",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Arrow => "arrow-up-right",
            Tool::Box => "square",
            Tool::Redact => "redact",
            Tool::Crop => "crop",
        }
    }

    /// Single-key shortcut shown in tooltips (Shottr-style).
    pub fn key(self) -> &'static str {
        match self {
            Tool::Arrow => "a",
            Tool::Box => "r",
            Tool::Redact => "b",
            Tool::Crop => "c",
        }
    }
}

/// One annotation, in image pixel coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Arrow {
        from: (f32, f32),
        to: (f32, f32),
    },
    Box(Rect),
    /// `auto` = inserted by PII auto-blur (still undoable).
    Redact {
        rect: Rect,
        auto: bool,
    },
    Crop(Rect),
}

impl Op {
    /// Build the op a drag with `tool` produces; `None` for degenerate drags.
    pub fn from_drag(
        tool: Tool,
        a: (f32, f32),
        b: (f32, f32),
        img: (u32, u32),
        min: f32,
    ) -> Option<Op> {
        let bounds = (img.0 as f32, img.1 as f32);
        match tool {
            Tool::Arrow => {
                let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
                (len >= min).then_some(Op::Arrow { from: a, to: b })
            }
            _ => {
                let r = Rect::from_drag(a, b, bounds);
                if r.is_click(min) {
                    return None;
                }
                Some(match tool {
                    Tool::Box => Op::Box(r),
                    Tool::Redact => Op::Redact {
                        rect: r,
                        auto: false,
                    },
                    _ => Op::Crop(r),
                })
            }
        }
    }
}

/// Average each `block`×`block` cell of `rect` (BGRA, in place). Not reversible for
/// blocks ≥ ~8 px, unlike a light blur.
pub fn pixelate(img: &mut CapturedImage, rect: PixelRect, block: u32) {
    let block = block.max(1);
    let stride = img.width as usize * 4;
    let x_end = (rect.x + rect.w).min(img.width);
    let y_end = (rect.y + rect.h).min(img.height);
    let mut by = rect.y;
    while by < y_end {
        let bh = block.min(y_end - by);
        let mut bx = rect.x;
        while bx < x_end {
            let bw = block.min(x_end - bx);
            let mut sum = [0u32; 4];
            for y in by..by + bh {
                let row = y as usize * stride;
                for x in bx..bx + bw {
                    let i = row + x as usize * 4;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += img.bgra[i + c] as u32;
                    }
                }
            }
            let n = bw * bh;
            let avg = sum.map(|s| (s / n) as u8);
            for y in by..by + bh {
                let row = y as usize * stride;
                for x in bx..bx + bw {
                    let i = row + x as usize * 4;
                    img.bgra[i..i + 4].copy_from_slice(&avg);
                }
            }
            bx += bw;
        }
        by += bh;
    }
}

/// Annotation stroke width in image pixels.
pub fn stroke_px(scale: f32) -> f32 {
    tokens::STROKE * scale.max(1.)
}

fn block_px(scale: f32) -> u32 {
    (tokens::PIXELATE_BLOCK * scale.max(1.)).round() as u32
}

/// The captured pixels, immutable and shared: cloning is cheap, and the same buffer is
/// what GPUI draws when no redaction is in effect.
#[derive(Clone)]
pub struct Base {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pixels: Arc<RenderImage>,
}

impl Base {
    /// Moves `img`'s buffer (no copy).
    pub fn new(img: CapturedImage) -> Self {
        let (width, height, scale) = (img.width, img.height, img.scale);
        match crate::overlay::render_image(img) {
            Some(pixels) => Self {
                width,
                height,
                scale,
                pixels,
            },
            None => Self::empty(),
        }
    }

    pub fn empty() -> Self {
        let buf = image::RgbaImage::new(0, 0);
        Self {
            width: 0,
            height: 0,
            scale: 1.,
            pixels: Arc::new(RenderImage::new(vec![image::Frame::new(buf)])),
        }
    }

    /// BGRA, `width * 4` stride.
    pub fn bgra(&self) -> &[u8] {
        self.pixels.as_bytes(0).unwrap_or_default()
    }

    /// The shared on-screen image (same buffer).
    pub fn render_image(&self) -> Arc<RenderImage> {
        self.pixels.clone()
    }

    /// An owned copy, for export / OCR.
    pub fn to_image(&self) -> CapturedImage {
        CapturedImage::new(self.width, self.height, self.scale, self.bgra().to_vec())
    }
}

#[derive(Clone)]
pub struct Doc {
    pub base: Base,
    ops: Vec<Op>,
    /// Number of ops in effect (ops after it are redo history).
    cursor: usize,
    /// Bumped whenever the ops in effect change, so views can cache derived data.
    generation: u64,
}

impl Doc {
    pub fn new(base: CapturedImage) -> Self {
        Self {
            base: Base::new(base),
            ops: Vec::new(),
            cursor: 0,
            generation: 0,
        }
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops[..self.cursor]
    }

    /// Changes whenever `ops()` changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn push(&mut self, op: Op) {
        self.ops.truncate(self.cursor);
        self.ops.push(op);
        self.cursor = self.ops.len();
        self.generation += 1;
    }

    pub fn undo(&mut self) -> Option<&Op> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        self.generation += 1;
        self.ops.get(self.cursor)
    }

    pub fn redo(&mut self) -> Option<&Op> {
        if self.cursor >= self.ops.len() {
            return None;
        }
        self.cursor += 1;
        self.generation += 1;
        self.ops.get(self.cursor - 1)
    }

    pub fn is_annotated(&self) -> bool {
        self.cursor > 0
    }

    pub fn auto_redactions(&self) -> usize {
        self.ops()
            .iter()
            .filter(|o| matches!(o, Op::Redact { auto: true, .. }))
            .count()
    }

    /// The latest crop in effect, in pixels.
    pub fn crop(&self) -> Option<PixelRect> {
        self.ops().iter().rev().find_map(|o| match o {
            Op::Crop(r) => Some(r.pixels(self.base.width, self.base.height)),
            _ => None,
        })
    }

    /// Visible region (crop or the whole image), in pixels.
    pub fn view(&self) -> PixelRect {
        self.crop().unwrap_or(PixelRect {
            x: 0,
            y: 0,
            w: self.base.width,
            h: self.base.height,
        })
    }

    /// Fingerprint of the redactions in effect: re-render only when it changes.
    pub fn redaction_key(&self) -> Vec<PixelRect> {
        self.ops()
            .iter()
            .filter_map(|o| match o {
                Op::Redact { rect, .. } => Some(rect.pixels(self.base.width, self.base.height)),
                _ => None,
            })
            .collect()
    }

    /// Base image with redactions applied (full size; crop is a viewport).
    pub fn rendered(&self) -> CapturedImage {
        let mut img = self.base.to_image();
        let block = block_px(img.scale);
        for r in self.redaction_key() {
            pixelate(&mut img, r, block);
        }
        img
    }

    /// Vector shapes for arrows and boxes, offset by `origin` (crop origin), in pixels.
    pub fn shapes(&self, origin: (f32, f32), ink: Rgba) -> Vec<Shape> {
        let width = stroke_px(self.base.scale);
        let mut out = Vec::new();
        for op in self.ops() {
            match op {
                Op::Arrow { from, to } => {
                    let f = (from.0 - origin.0, from.1 - origin.1);
                    let t = (to.0 - origin.0, to.1 - origin.1);
                    let (shaft_end, head) = arrow(f, t, width);
                    out.push(Shape::Line {
                        from: f,
                        to: shaft_end,
                        width,
                        color: ink,
                    });
                    out.push(Shape::FillPolygon {
                        points: head.to_vec(),
                        color: ink,
                    });
                }
                Op::Box(r) => out.push(Shape::StrokeRect {
                    rect: (r.x - origin.0, r.y - origin.1, r.w, r.h),
                    width,
                    color: ink,
                }),
                Op::Redact { .. } | Op::Crop(_) => {}
            }
        }
        out
    }

    /// Final image: redactions, crop, then arrows/boxes drawn antialiased by the OS.
    pub fn export(&self, ink: Rgba) -> Result<CapturedImage, PlatformError> {
        let rendered = self.rendered();
        let view = self.view();
        let mut out = if view.w == rendered.width && view.h == rendered.height {
            rendered
        } else {
            rendered
                .crop(view)
                .ok_or_else(|| PlatformError("empty crop".into()))?
        };
        let shapes = self.shapes((view.x as f32, view.y as f32), ink);
        if !shapes.is_empty() {
            out.draw(&shapes)?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> CapturedImage {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 0 } else { 200 };
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        CapturedImage::new(w, h, 1.0, px)
    }

    #[test]
    fn pixelate_averages_blocks_inside_rect_only() {
        let mut img = checker(8, 8);
        pixelate(
            &mut img,
            PixelRect {
                x: 0,
                y: 0,
                w: 4,
                h: 4,
            },
            4,
        );
        // Inside: every pixel is the block average (100).
        assert_eq!(&img.bgra[0..4], &[100, 100, 100, 255]);
        assert_eq!(
            &img.bgra[(3 * 8 + 3) * 4..(3 * 8 + 3) * 4 + 4],
            &[100, 100, 100, 255]
        );
        // Outside: untouched checkerboard.
        assert_eq!(img.bgra[(4 * 8 + 4) * 4], 0);
        assert_eq!(img.bgra[(4 * 8 + 5) * 4], 200);
    }

    #[test]
    fn pixelate_handles_partial_blocks_and_out_of_range() {
        let mut img = checker(5, 3);
        pixelate(
            &mut img,
            PixelRect {
                x: 3,
                y: 1,
                w: 10,
                h: 10,
            },
            4,
        );
        assert_eq!(img.bgra.len(), 5 * 3 * 4);
    }

    #[test]
    fn base_shares_one_buffer_with_the_render_image() {
        let img = checker(4, 2);
        let pixels = img.bgra.clone();
        let d = Doc::new(img);
        let on_screen = d.base.render_image();
        // Same allocation, not a copy.
        assert!(std::ptr::eq(
            d.base.bgra().as_ptr(),
            on_screen.as_bytes(0).unwrap().as_ptr()
        ));
        let copy = d.clone();
        assert!(std::ptr::eq(
            copy.base.bgra().as_ptr(),
            d.base.bgra().as_ptr()
        ));
        assert_eq!(d.base.to_image().bgra, pixels);
        assert_eq!(d.rendered().bgra, pixels);
    }

    #[test]
    fn undo_redo_truncates_history() {
        let mut d = Doc::new(checker(10, 10));
        d.push(Op::Box(Rect::new(1., 1., 3., 3.)));
        d.push(Op::Arrow {
            from: (0., 0.),
            to: (5., 5.),
        });
        assert_eq!(d.ops().len(), 2);
        assert!(d.undo().is_some());
        assert_eq!(d.ops().len(), 1);
        assert!(d.redo().is_some());
        assert!(d.redo().is_none());
        d.undo();
        d.push(Op::Crop(Rect::new(2., 2., 5., 5.)));
        assert!(d.redo().is_none(), "new op drops redo history");
        assert_eq!(
            d.view(),
            PixelRect {
                x: 2,
                y: 2,
                w: 5,
                h: 5
            }
        );
        d.undo();
        d.undo();
        assert!(!d.is_annotated());
        assert_eq!(d.view().w, 10);
    }

    #[test]
    fn drags_become_ops() {
        let img = (100, 100);
        assert!(Op::from_drag(Tool::Box, (1., 1.), (2., 30.), img, 4.).is_none());
        assert_eq!(
            Op::from_drag(Tool::Redact, (50., 50.), (10., 20.), img, 4.),
            Some(Op::Redact {
                rect: Rect::new(10., 20., 40., 30.),
                auto: false
            })
        );
        assert!(matches!(
            Op::from_drag(Tool::Arrow, (0., 0.), (10., 0.), img, 4.),
            Some(Op::Arrow { .. })
        ));
    }

    #[test]
    fn export_crops_and_offsets_shapes() {
        let mut d = Doc::new(checker(20, 20));
        d.push(Op::Box(Rect::new(5., 5., 4., 4.)));
        d.push(Op::Crop(Rect::new(4., 4., 10., 10.)));
        let shapes = d.shapes((4., 4.), [1., 0., 0., 1.]);
        assert!(matches!(
            shapes[0],
            Shape::StrokeRect {
                rect: (1., 1., 4., 4.),
                ..
            }
        ));
        #[cfg(target_os = "macos")]
        {
            let out = d.export([1., 0., 0., 1.]).unwrap();
            assert_eq!((out.width, out.height), (10, 10));
        }
    }
}
