//! Software rendering for PhoneKey's window (replaces pygame.Surface / pygame.draw / font rendering).
//!
//! A [`Canvas`] is a premultiplied RGBA8 pixel buffer. Rectangles, rounded rectangles and circles
//! are anti-aliased by exact coverage and fast (spans of solid colour are filled directly); lines,
//! polylines and polygons go through tiny-skia (anti-aliased paths).
//!
//! Differences from pygame.draw that matter:
//! * Everything is anti-aliased, and coloured with source-over alpha blending. pygame writes a
//!   colour's alpha straight into a SRCALPHA surface (no blending), so a translucent ring drawn over
//!   its own translucent fill comes out slightly more opaque here.
//! * Coordinates of circles, lines and polygons are pixel indices like in pygame: the point (x, y)
//!   is the centre of pixel (x, y). Rectangles use their edges (`x..x+w`). A circle of radius r has
//!   a diameter of 2r+1 pixels, like pygame's.
//! * `width` as in pygame: 0 fills, >0 draws that many pixels, inside the shape for rect/circle.
//!   Horizontal and vertical lines on whole pixels are drawn crisp (no anti-aliasing).

mod color;
mod image;
mod rect;
mod shadow;
mod shapes;
mod text;

pub use color::Color;
pub use image::Image;
pub use rect::{Anchor, Rect};
pub use text::{Font, GlyphBounds, Weight};

use shapes::{Disc, RRect, Surf, blend_px, fill_shape, ring_shape};
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

pub struct Canvas {
    pm: Pixmap,
    clip: Rect,
    mask: Option<Mask>, // `clip` as a tiny-skia mask (built when a path is drawn under a clip)
    replace: bool,
}

fn paint(c: Color, replace: bool) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    if replace {
        p.blend_mode = tiny_skia::BlendMode::Source;
    }
    p
}

impl Canvas {
    /// A transparent canvas (at least 1 x 1).
    pub fn new(w: i32, h: i32) -> Canvas {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        Canvas { pm: Pixmap::new(w, h).expect("canvas size"), clip: Rect::new(0, 0, w as i32, h as i32), mask: None, replace: false }
    }

    /// Change the size. The content is lost (the new canvas is transparent) unless the size is the same.
    pub fn resize(&mut self, w: i32, h: i32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) != self.size() {
            *self = Canvas::new(w, h);
        }
    }

    /// `true`: shapes (rectangles, circles, lines, polygons) replace the pixels under them, colour and alpha
    /// both, instead of being blended over them: what pygame.draw does on a SRCALPHA surface (a later circle
    /// erases what an earlier one drew beneath it). Edge pixels are mixed in by their coverage. Text and
    /// `blit_*` always blend. Default `false`.
    pub fn set_replace(&mut self, on: bool) {
        self.replace = on;
    }

    pub fn width(&self) -> i32 {
        self.pm.width() as i32
    }
    pub fn height(&self) -> i32 {
        self.pm.height() as i32
    }
    /// (width, height), like `Surface.get_size()`.
    pub fn size(&self) -> (i32, i32) {
        (self.width(), self.height())
    }
    /// The whole canvas as a rectangle at (0, 0), like `Surface.get_rect()`.
    pub fn rect_all(&self) -> Rect {
        Rect::new(0, 0, self.width(), self.height())
    }

    /// Premultiplied RGBA bytes, row by row (`width * 4` bytes per row).
    pub fn data(&self) -> &[u8] {
        self.pm.data()
    }

    /// Raw premultiplied RGBA of one pixel; (0, 0, 0, 0) outside the canvas.
    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.width() || y >= self.height() {
            return [0; 4];
        }
        let i = ((y * self.width() + x) * 4) as usize;
        let d = self.pm.data();
        [d[i], d[i + 1], d[i + 2], d[i + 3]]
    }

    /// Straight (not premultiplied) RGBA bytes, `width * height * 4` of them (for cursors, PNG...).
    pub fn to_rgba(&self) -> Vec<u8> {
        image::unpremultiply(self.pm.data())
    }

    /// A copy as an [`Image`].
    pub fn to_image(&self) -> Image {
        Image { pm: self.pm.clone() }
    }

    /// Encode as PNG (for screenshots and tests).
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        image::encode_png(self.pm.width(), self.pm.height(), self.pm.data())
    }

    // ---- clip --------------------------------------------------------------------------

    /// Limit drawing to `r` (None: the whole canvas), like `Surface.set_clip`.
    pub fn set_clip(&mut self, r: Option<Rect>) {
        let all = self.rect_all();
        self.clip = match r {
            Some(r) => r.clip(&all),
            None => all,
        };
        self.mask = None;
    }

    /// The current clip rectangle (the whole canvas when none is set), like `Surface.get_clip()`.
    pub fn clip(&self) -> Rect {
        self.clip
    }

    fn surf(&mut self) -> Surf<'_> {
        let w = self.pm.width() as i32;
        let clip = self.clip;
        Surf { data: self.pm.data_mut(), w, clip, replace: self.replace }
    }

    /// Build the clip mask when a clip is set (tiny-skia paths need it); None when drawing is unclipped.
    fn ensure_mask(&mut self) {
        if self.clip == self.rect_all() || self.mask.is_some() {
            return;
        }
        let c = self.clip;
        let mask = Mask::new(self.pm.width(), self.pm.height()).and_then(|mut m| {
            let r = tiny_skia::Rect::from_xywh(c.x as f32, c.y as f32, c.w as f32, c.h as f32)?;
            m.fill_path(&PathBuilder::from_rect(r), FillRule::Winding, false, Transform::identity());
            Some(m)
        });
        self.mask = mask;
    }

    // ---- filling and rectangles ---------------------------------------------------------

    /// Set every pixel (also outside the clip) to `c`, replacing what was there.
    pub fn clear(&mut self, c: impl Into<Color>) {
        let c: Color = c.into();
        let a = c.a as u32;
        let px = [
            shapes::mul255(c.r as u32, a) as u8,
            shapes::mul255(c.g as u32, a) as u8,
            shapes::mul255(c.b as u32, a) as u8,
            c.a,
        ];
        for d in self.pm.data_mut().chunks_exact_mut(4) {
            d.copy_from_slice(&px);
        }
    }

    /// Fill a rectangle (limited by the clip), alpha-blended.
    pub fn fill_rect(&mut self, r: Rect, c: impl Into<Color>) {
        let c: Color = c.into();
        self.surf().fill_rect(r, c);
    }

    /// `pygame.draw.rect`: `width` 0 fills; `width` > 0 draws a border of that many pixels inside `r`;
    /// `border_radius` rounds the corners.
    pub fn rect(&mut self, r: Rect, c: impl Into<Color>, width: i32, border_radius: i32) {
        let c: Color = c.into();
        if r.is_empty() || width < 0 || c.a == 0 {
            return;
        }
        let fill = width == 0 || width * 2 >= r.w.min(r.h);
        let mut s = self.surf();
        if border_radius <= 0 {
            if fill {
                s.fill_rect(r, c);
            } else {
                s.fill_rect(Rect::new(r.x, r.y, r.w, width), c);
                s.fill_rect(Rect::new(r.x, r.bottom() - width, r.w, width), c);
                s.fill_rect(Rect::new(r.x, r.y + width, width, r.h - 2 * width), c);
                s.fill_rect(Rect::new(r.right() - width, r.y + width, width, r.h - 2 * width), c);
            }
            return;
        }
        let outer = RRect::new(r, border_radius as f32);
        if fill {
            fill_shape(&mut s, &outer, c);
        } else {
            let inner_rect = Rect::new(r.x + width, r.y + width, r.w - 2 * width, r.h - 2 * width);
            let inner = RRect::new(inner_rect, (border_radius - width).max(0) as f32);
            ring_shape(&mut s, &outer, &inner, c);
        }
    }

    /// `pygame.draw.circle`: centre (a pixel index, may be fractional), radius, `width` 0 = filled.
    pub fn circle(&mut self, center: (f32, f32), radius: f32, c: impl Into<Color>, width: i32) {
        let c: Color = c.into();
        if radius < 1.0 || width < 0 || c.a == 0 {
            return;
        }
        let (cx, cy) = (center.0 + 0.5, center.1 + 0.5);
        let outer = Disc { cx, cy, r: radius + 0.5 };
        let mut s = self.surf();
        if width == 0 || width as f32 >= radius {
            fill_shape(&mut s, &outer, c);
        } else {
            let inner = Disc { cx, cy, r: radius - width as f32 + 0.5 };
            ring_shape(&mut s, &outer, &inner, c);
        }
    }

    // ---- lines and polygons ---------------------------------------------------------------

    /// `pygame.draw.line` (butt ends). Horizontal/vertical lines on whole pixels are crisp.
    pub fn line(&mut self, p0: (f32, f32), p1: (f32, f32), c: impl Into<Color>, width: i32) {
        let c: Color = c.into();
        if width < 1 || c.a == 0 {
            return;
        }
        let whole = |v: f32| v.fract() == 0.0;
        if whole(p0.0) && whole(p0.1) && whole(p1.0) && whole(p1.1) {
            let (x0, y0, x1, y1) = (p0.0 as i32, p0.1 as i32, p1.0 as i32, p1.1 as i32);
            let off = (width - 1) / 2;
            if y0 == y1 {
                self.surf().fill_rect(Rect::new(x0.min(x1), y0 - off, (x1 - x0).abs() + 1, width), c);
                return;
            }
            if x0 == x1 {
                self.surf().fill_rect(Rect::new(x0 - off, y0.min(y1), width, (y1 - y0).abs() + 1), c);
                return;
            }
        }
        self.stroke(&[p0, p1], false, c, width as f32, LineJoin::Miter);
    }

    /// `pygame.draw.lines`: a connected polyline (closed: the last point joins the first).
    pub fn lines(&mut self, points: &[(f32, f32)], closed: bool, c: impl Into<Color>, width: i32) {
        let c: Color = c.into();
        if width < 1 || points.len() < 2 || c.a == 0 {
            return;
        }
        self.stroke(points, closed, c, width as f32, LineJoin::Round);
    }

    /// `pygame.draw.polygon`: `width` 0 fills it, otherwise its outline of that width.
    pub fn polygon(&mut self, points: &[(f32, f32)], c: impl Into<Color>, width: i32) {
        let c: Color = c.into();
        if width < 0 || points.len() < 3 || c.a == 0 {
            return;
        }
        if width == 0 {
            let Some(path) = poly_path(points, true) else { return };
            if self.clip.is_empty() {
                return;
            }
            let p = paint(c, self.replace);
            self.ensure_mask();
            let mask = if self.clip == self.rect_all() { None } else { self.mask.as_ref() };
            self.pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), mask);
        } else {
            self.stroke(points, true, c, width as f32, LineJoin::Miter);
        }
    }

    fn stroke(&mut self, points: &[(f32, f32)], closed: bool, c: Color, width: f32, join: LineJoin) {
        let Some(path) = poly_path(points, closed) else { return };
        if self.clip.is_empty() {
            return;
        }
        let st = Stroke { width, line_cap: LineCap::Butt, line_join: join, miter_limit: 3.0, dash: None };
        let p = paint(c, self.replace);
        self.ensure_mask();
        let mask = if self.clip == self.rect_all() { None } else { self.mask.as_ref() };
        self.pm.stroke_path(&path, &p, &st, Transform::identity(), mask);
    }

    // ---- blitting -------------------------------------------------------------------------------

    /// Draw `src` with its top-left at (x, y), alpha-compositing (source-over): for SRCALPHA overlays.
    pub fn blit_canvas(&mut self, src: &Canvas, x: i32, y: i32) {
        let mut s = self.surf();
        blit_pixmap(&mut s, &src.pm, x, y);
    }

    /// Draw an image with its top-left at (x, y), alpha-compositing.
    pub fn blit_image(&mut self, img: &Image, x: i32, y: i32) {
        let mut s = self.surf();
        blit_pixmap(&mut s, &img.pm, x, y);
    }

    /// Draw an image scaled smoothly to `r`. Scaling is not cached: for a big picture drawn every
    /// frame, scale once with [`Image::smoothscale`] and `blit_image` the result.
    pub fn blit_image_scaled(&mut self, img: &Image, r: Rect) {
        if r.is_empty() {
            return;
        }
        if img.size() == (r.w, r.h) {
            self.blit_image(img, r.x, r.y);
        } else {
            let scaled = img.smoothscale(r.w as u32, r.h as u32);
            self.blit_image(&scaled, r.x, r.y);
        }
    }

    // ---- text ----------------------------------------------------------------------------------

    /// `s` rendered on a transparent canvas of exactly its size (like `font.render(s, True, color)`),
    /// to cache and `blit_canvas` later.
    pub fn from_text(font: &Font, s: &str, c: impl Into<Color>) -> Canvas {
        let (w, h) = font.size(s);
        let mut canvas = Canvas::new(w.max(1), h.max(1));
        canvas.text(font, s, 0, 0, c);
        canvas
    }

    /// Draw `s` with its top-left at (x, y); returns the rectangle the text occupies.
    pub fn text(&mut self, font: &Font, s: &str, x: i32, y: i32, c: impl Into<Color>) -> Rect {
        let c: Color = c.into();
        let (w, h) = font.size(s);
        let base = y + font.ascent();
        if c.a != 0 {
            let mut surf = self.surf();
            font.layout(s, |g, pen| {
                if g.w == 0 || g.h == 0 {
                    return;
                }
                let (gx, gy) = (x + pen + g.xmin, base - (g.ymin + g.h as i32));
                let r = Rect::new(gx, gy, g.w as i32, g.h as i32).clip(&surf.clip);
                for yy in r.y..r.bottom() {
                    let row = &g.bitmap[(yy - gy) as usize * g.w..][..g.w];
                    for xx in r.x..r.right() {
                        let cov = row[(xx - gx) as usize] as u32;
                        if cov != 0 {
                            surf.px(xx, yy, c, cov);
                        }
                    }
                }
            });
        }
        Rect::new(x, y, w, h)
    }

    /// Draw `s` so that `anchor` of its box sits at `pos` (like `Text.draw(..., anchor="center")`
    /// in ui.py); returns the rectangle the text occupies.
    pub fn text_anchored(&mut self, font: &Font, s: &str, anchor: Anchor, pos: (i32, i32), c: impl Into<Color>) -> Rect {
        let (w, h) = font.size(s);
        let r = Rect::anchored(anchor, pos, w, h);
        self.text(font, s, r.x, r.y, c)
    }
}

fn poly_path(points: &[(f32, f32)], closed: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        // pixel indices are pixel centres
        let (x, y) = (p.0 + 0.5, p.1 + 0.5);
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if closed {
        pb.close();
    }
    pb.finish()
}

/// Source-over blit of a premultiplied pixmap, clipped.
fn blit_pixmap(s: &mut Surf, src: &Pixmap, x: i32, y: i32) {
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let r = Rect::new(x, y, sw, sh).clip(&s.clip);
    if r.is_empty() {
        return;
    }
    let sdata = src.data();
    let n = r.w as usize * 4;
    for yy in r.y..r.bottom() {
        let so = (((yy - y) * sw + (r.x - x)) * 4) as usize;
        let srow = &sdata[so..so + n];
        let dof = ((yy * s.w + r.x) * 4) as usize;
        let drow = &mut s.data[dof..dof + n];
        if srow.chunks_exact(4).all(|p| p[3] == 255) {
            drow.copy_from_slice(srow);
            continue;
        }
        for (d, p) in drow.chunks_exact_mut(4).zip(srow.chunks_exact(4)) {
            match p[3] {
                0 => {}
                255 => d.copy_from_slice(p),
                a => blend_px(d, [p[0] as u32, p[1] as u32, p[2] as u32, a as u32]),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(c: &Canvas, x: i32, y: i32) -> (u8, u8, u8) {
        let p = c.pixel(x, y);
        (p[0], p[1], p[2])
    }

    #[test]
    fn fill_and_clear() {
        let mut c = Canvas::new(20, 10);
        c.clear((10, 20, 30));
        assert_eq!(c.pixel(5, 5), [10, 20, 30, 255]);
        c.fill_rect(Rect::new(2, 2, 4, 4), (200, 0, 0));
        assert_eq!(opaque(&c, 2, 2), (200, 0, 0));
        assert_eq!(opaque(&c, 5, 5), (200, 0, 0));
        assert_eq!(opaque(&c, 6, 6), (10, 20, 30));
        // outside the canvas: no panic
        c.fill_rect(Rect::new(-5, -5, 100, 100), (1, 2, 3));
        c.fill_rect(Rect::new(50, 50, 10, 10), (1, 2, 3));
    }

    #[test]
    fn translucent_fill_blends() {
        let mut c = Canvas::new(4, 4);
        c.clear((0, 0, 0));
        c.fill_rect(Rect::new(0, 0, 4, 4), (255, 255, 255, 128));
        let p = c.pixel(1, 1);
        assert!((p[0] as i32 - 128).abs() <= 1 && p[3] == 255, "{p:?}");
    }

    #[test]
    fn clip_limits_drawing() {
        let mut c = Canvas::new(20, 20);
        c.clear((0, 0, 0));
        c.set_clip(Some(Rect::new(5, 5, 5, 5)));
        c.fill_rect(Rect::new(0, 0, 20, 20), (255, 255, 255));
        c.circle((10.0, 10.0), 8.0, (255, 0, 0), 0);
        c.line((0.0, 19.0), (19.0, 19.0), (0, 255, 0), 3);
        assert_eq!(c.pixel(4, 4), [0, 0, 0, 255]);
        assert_ne!(c.pixel(5, 5), [0, 0, 0, 255]);
        assert_eq!(c.pixel(7, 7), [255, 0, 0, 255]);
        assert_eq!(c.pixel(10, 7), [0, 0, 0, 255]); // outside the clip
        assert_eq!(c.pixel(7, 10), [0, 0, 0, 255]);
        c.set_clip(None);
        assert_eq!(c.clip(), Rect::new(0, 0, 20, 20));
    }

    #[test]
    fn rect_border_is_inside_and_crisp() {
        let mut c = Canvas::new(30, 30);
        c.clear((0, 0, 0));
        c.rect(Rect::new(5, 5, 20, 20), (255, 255, 255), 2, 0);
        assert_eq!(opaque(&c, 5, 5), (255, 255, 255));
        assert_eq!(opaque(&c, 6, 12), (255, 255, 255));
        assert_eq!(opaque(&c, 7, 12), (0, 0, 0));
        assert_eq!(opaque(&c, 24, 24), (255, 255, 255));
        assert_eq!(opaque(&c, 25, 25), (0, 0, 0));
        assert_eq!(opaque(&c, 4, 4), (0, 0, 0));
    }

    #[test]
    fn rounded_rect_cuts_corners() {
        let mut c = Canvas::new(40, 40);
        c.clear((0, 0, 0));
        c.rect(Rect::new(0, 0, 40, 40), (255, 255, 255), 0, 12);
        assert_eq!(c.pixel(20, 20), [255, 255, 255, 255]);
        assert_eq!(c.pixel(20, 0), [255, 255, 255, 255]);
        assert_eq!(c.pixel(0, 0), [0, 0, 0, 255]); // corner is cut
        let edge = c.pixel(3, 3)[0]; // on the anti-aliased arc
        assert!(edge > 0 && edge < 255, "{edge}");
    }

    #[test]
    fn rounded_border_ring() {
        let mut c = Canvas::new(60, 40);
        c.clear((0, 0, 0));
        c.rect(Rect::new(0, 0, 60, 40), (255, 255, 255), 2, 8);
        assert_eq!(c.pixel(30, 0)[0], 255);
        assert_eq!(c.pixel(30, 1)[0], 255);
        assert_eq!(c.pixel(30, 2)[0], 0);
        assert_eq!(c.pixel(0, 20)[0], 255);
        assert_eq!(c.pixel(30, 20)[0], 0);
        assert_eq!(c.pixel(0, 0)[0], 0);
    }

    #[test]
    fn circle_filled_and_ring() {
        let mut c = Canvas::new(40, 40);
        c.clear((0, 0, 0));
        c.circle((20.0, 20.0), 10.0, (255, 255, 255), 0);
        assert_eq!(c.pixel(20, 20)[0], 255);
        assert_eq!(c.pixel(20, 11)[0], 255);
        assert_eq!(c.pixel(20, 30)[0], 255); // diameter 2r + 1
        assert_eq!(c.pixel(20, 31)[0], 0);
        assert_eq!(c.pixel(2, 2)[0], 0);
        c.clear((0, 0, 0));
        c.circle((20.0, 20.0), 10.0, (255, 255, 255), 2);
        assert_eq!(c.pixel(20, 20)[0], 0);
        assert_eq!(c.pixel(20, 11)[0], 255);
        assert_eq!(c.pixel(20, 13)[0], 0);
    }

    #[test]
    fn lines_and_polygons() {
        let mut c = Canvas::new(40, 40);
        c.clear((0, 0, 0));
        c.line((5.0, 10.0), (30.0, 10.0), (255, 255, 255), 1);
        assert_eq!(c.pixel(5, 10)[0], 255);
        assert_eq!(c.pixel(30, 10)[0], 255);
        assert_eq!(c.pixel(31, 10)[0], 0);
        assert_eq!(c.pixel(15, 9)[0], 0);
        assert_eq!(c.pixel(15, 11)[0], 0);
        c.line((10.0, 15.0), (10.0, 35.0), (255, 255, 255), 2);
        assert_eq!(c.pixel(10, 20)[0], 255);
        assert_eq!(c.pixel(11, 20)[0], 255);
        assert_eq!(c.pixel(9, 20)[0], 0);
        // diagonal line is anti-aliased and lands on the right pixels
        c.clear((0, 0, 0));
        c.line((0.0, 0.0), (30.0, 30.0), (255, 255, 255), 1);
        assert!(c.pixel(15, 15)[0] > 100);
        assert_eq!(c.pixel(30, 2)[0], 0);
        // filled triangle
        c.clear((0, 0, 0));
        c.polygon(&[(5.0, 5.0), (30.0, 5.0), (5.0, 30.0)], (255, 0, 0), 0);
        assert_eq!(c.pixel(8, 8), [255, 0, 0, 255]);
        assert_eq!(c.pixel(30, 30)[0], 0);
        // polyline
        c.clear((0, 0, 0));
        c.lines(&[(2.0, 2.0), (20.0, 2.0), (20.0, 20.0)], false, (0, 255, 0), 2);
        assert!(c.pixel(10, 2)[1] > 128);
        assert!(c.pixel(20, 10)[1] > 128);
    }

    #[test]
    fn blit_composites_overlay() {
        let mut base = Canvas::new(10, 10);
        base.clear((0, 0, 100));
        let mut ov = Canvas::new(6, 6);
        ov.fill_rect(Rect::new(0, 0, 3, 6), (255, 0, 0, 128));
        ov.fill_rect(Rect::new(3, 0, 3, 6), (0, 255, 0));
        base.blit_canvas(&ov, 2, 2);
        let p = base.pixel(2, 2);
        assert!(p[0] > 120 && p[0] < 135 && p[2] > 45 && p[2] < 55 && p[3] == 255, "{p:?}");
        assert_eq!(base.pixel(6, 3), [0, 255, 0, 255]);
        assert_eq!(base.pixel(0, 0), [0, 0, 100, 255]);
        base.blit_canvas(&ov, -3, -3); // partly outside
        base.blit_canvas(&ov, 9, 9);
    }

    #[test]
    fn text_draws_pixels_and_returns_its_box() {
        let font = Font::load(16, false);
        let mut c = Canvas::new(120, 40);
        c.clear((0, 0, 0));
        let r = c.text(&font, "Hello", 4, 6, (255, 255, 255));
        assert_eq!((r.x, r.y), (4, 6));
        assert!(r.w > 20 && r.h >= 16);
        let lit = (0..40).flat_map(|y| (0..120).map(move |x| (x, y))).filter(|&(x, y)| c.pixel(x, y)[0] > 0).count();
        assert!(lit > 40, "{lit}");
        // everything lit is inside the returned box (plus a pixel of overhang)
        for y in 0..40 {
            for x in 0..120 {
                if c.pixel(x, y)[0] > 0 {
                    assert!(r.inflate(4, 4).contains(x, y), "{x},{y} {r:?}");
                }
            }
        }
        let mid = c.text_anchored(&font, "Hi", Anchor::Center, (60, 30), (255, 0, 0));
        assert_eq!(mid.center(), (60, 30));
    }

    #[test]
    fn straight_rgba_and_cached_text() {
        let mut c = Canvas::new(2, 1);
        c.fill_rect(Rect::new(0, 0, 1, 1), (200, 100, 50, 128));
        c.fill_rect(Rect::new(1, 0, 1, 1), (9, 8, 7));
        let rgba = c.to_rgba();
        assert_eq!(&rgba[4..], &[9, 8, 7, 255]);
        assert!(rgba[3] == 128 && (rgba[0] as i32 - 200).abs() <= 2 && (rgba[1] as i32 - 100).abs() <= 2);
        let font = Font::load(14, true);
        let t = Canvas::from_text(&font, "Hi", (255, 255, 255));
        assert_eq!(t.size(), font.size("Hi"));
        let mut direct = Canvas::new(40, 30);
        direct.text(&font, "Hi", 5, 4, (255, 255, 255));
        let mut cached = Canvas::new(40, 30);
        cached.blit_canvas(&t, 5, 4);
        assert_eq!(direct.data(), cached.data());
    }

    #[test]
    fn resize_and_png() {
        let mut c = Canvas::new(8, 8);
        c.clear((9, 8, 7));
        c.resize(8, 8);
        assert_eq!(c.pixel(0, 0), [9, 8, 7, 255]);
        c.resize(16, 4);
        assert_eq!(c.size(), (16, 4));
        let png = c.to_png().unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let img = Image::from_png(&png).unwrap();
        c.blit_image_scaled(&img, Rect::new(0, 0, 8, 2));
    }

    #[test]
    fn full_frame_is_fast() {
        // 1600x900 of rounded boxes and ~100 strings must stay far below a frame
        let font = Font::load(13, false);
        let mut c = Canvas::new(1600, 900);
        let t = std::time::Instant::now();
        let n = 5;
        for _ in 0..n {
            c.clear((15, 17, 23));
            c.rect(Rect::new(1240, 0, 360, 900), (22, 25, 32), 0, 0);
            for i in 0..30 {
                let r = Rect::new(1256, 16 + i * 30, 328, 26);
                c.rect(r, (33, 37, 47), 0, 6);
                c.rect(r, (55, 61, 77), 1, 6);
            }
            for i in 0..100 {
                c.text(&font, "Mouse look sensitivity 1.25", 20 + (i % 4) * 300, 20 + (i / 4) * 20, (228, 232, 240));
            }
        }
        let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        eprintln!("full frame: {per:.2} ms (debug builds are slow)");
        assert!(per < 400.0);
    }
}
