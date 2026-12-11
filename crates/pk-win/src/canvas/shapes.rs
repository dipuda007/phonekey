//! Anti-aliased shapes by coverage: rounded rectangles and circles (filled or as a ring).
//!
//! Each shape tells its coverage at a pixel centre (a signed-distance edge, one pixel wide) and
//! the span of each row that is fully covered. Fully covered spans are filled at memory speed;
//! only the edge pixels are evaluated one by one. That keeps full-window redraws cheap.

use super::color::Color;
use super::rect::Rect;

/// Pixel buffer being drawn into: premultiplied RGBA8, `w` pixels per row, drawing limited to `clip`.
pub(crate) struct Surf<'a> {
    pub data: &'a mut [u8],
    pub w: i32,
    pub clip: Rect,
    /// shapes replace the pixels under them instead of blending (see `Canvas::set_replace`)
    pub replace: bool,
}

#[inline]
pub(crate) fn mul255(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

/// Colour premultiplied by its alpha (and by `cov`, 0..=255), as (r, g, b, a).
#[inline]
pub(crate) fn premul(c: Color, cov: u32) -> [u32; 4] {
    let a = if cov >= 255 { c.a as u32 } else { mul255(c.a as u32, cov) };
    [mul255(c.r as u32, a), mul255(c.g as u32, a), mul255(c.b as u32, a), a]
}

/// Source-over of a premultiplied source pixel onto a premultiplied destination pixel.
#[inline]
pub(crate) fn blend_px(d: &mut [u8], s: [u32; 4]) {
    let inv = 255 - s[3];
    d[0] = (s[0] + mul255(d[0] as u32, inv)) as u8;
    d[1] = (s[1] + mul255(d[1] as u32, inv)) as u8;
    d[2] = (s[2] + mul255(d[2] as u32, inv)) as u8;
    d[3] = (s[3] + mul255(d[3] as u32, inv)) as u8;
}

impl Surf<'_> {
    /// Fill pixels `x0..x1` of row `y` (already inside the clip) with `c`.
    pub fn span(&mut self, y: i32, x0: i32, x1: i32, c: Color) {
        if x1 <= x0 || c.a == 0 {
            return;
        }
        let row = &mut self.data[((y * self.w + x0) * 4) as usize..((y * self.w + x1) * 4) as usize];
        if self.replace {
            let s = premul(c, 255);
            let px = [s[0] as u8, s[1] as u8, s[2] as u8, s[3] as u8];
            for d in row.chunks_exact_mut(4) {
                d.copy_from_slice(&px);
            }
        } else if c.a == 255 {
            let px = [c.r, c.g, c.b, 255];
            for d in row.chunks_exact_mut(4) {
                d.copy_from_slice(&px);
            }
        } else {
            let s = premul(c, 255);
            for d in row.chunks_exact_mut(4) {
                blend_px(d, s);
            }
        }
    }

    /// One pixel (inside the clip) with `cov` (0..=255) coverage.
    #[inline]
    pub fn px(&mut self, x: i32, y: i32, c: Color, cov: u32) {
        if cov == 0 {
            return;
        }
        let i = ((y * self.w + x) * 4) as usize;
        let d = &mut self.data[i..i + 4];
        if self.replace {
            let s = premul(c, 255);
            if cov >= 255 {
                d.copy_from_slice(&[s[0] as u8, s[1] as u8, s[2] as u8, s[3] as u8]);
            } else {
                for k in 0..4 {
                    d[k] = (mul255(d[k] as u32, 255 - cov) + mul255(s[k], cov)) as u8;
                }
            }
        } else if cov >= 255 && c.a == 255 {
            d.copy_from_slice(&[c.r, c.g, c.b, 255]);
        } else {
            blend_px(d, premul(c, cov));
        }
    }

    /// Fill a rectangle (clipped) with `c`, source-over.
    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let r = r.clip(&self.clip);
        for y in r.y..r.bottom() {
            self.span(y, r.x, r.right(), c);
        }
    }
}

pub(crate) trait Cover {
    /// Coverage 0..=1 of the pixel whose centre is (x, y).
    fn cov(&self, x: f32, y: f32) -> f32;
    /// Pixels `a..b` of the row whose centre line is `yc` that are certainly fully covered.
    fn solid(&self, yc: f32) -> Option<(i32, i32)>;
    /// Pixel bounds (every pixel with coverage > 0 is inside).
    fn bounds(&self) -> Rect;
}

#[inline]
fn to_cov(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32
}

/// Pixel range whose centres lie in `[lo, hi]` (continuous coordinates).
fn pixel_range(lo: f32, hi: f32) -> Option<(i32, i32)> {
    let a = (lo - 0.5).ceil() as i32;
    let b = (hi - 0.5).floor() as i32 + 1;
    if b > a { Some((a, b)) } else { None }
}

/// Rounded rectangle with the pixel edges `x, y, w, h` (continuous) and corner radius `r`.
pub(crate) struct RRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

impl RRect {
    pub fn new(rect: Rect, r: f32) -> RRect {
        let r = r.min(rect.w as f32 / 2.0).min(rect.h as f32 / 2.0).max(0.0);
        RRect { x: rect.x as f32, y: rect.y as f32, w: rect.w as f32, h: rect.h as f32, r }
    }
}

impl Cover for RRect {
    fn cov(&self, px: f32, py: f32) -> f32 {
        let (hx, hy) = (self.w / 2.0, self.h / 2.0);
        let qx = (px - (self.x + hx)).abs() - (hx - self.r);
        let qy = (py - (self.y + hy)).abs() - (hy - self.r);
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        let sd = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - self.r;
        (0.5 - sd).clamp(0.0, 1.0)
    }

    fn solid(&self, yc: f32) -> Option<(i32, i32)> {
        if yc < self.y + 0.5 || yc > self.y + self.h - 0.5 {
            return None;
        }
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        let dy = (yc - cy).abs() - (self.h / 2.0 - self.r);
        if dy <= 0.0 {
            return pixel_range(self.x, self.x + self.w);
        }
        let rr = self.r - 0.5;
        if rr <= 0.0 || dy > rr {
            return None;
        }
        let half = (self.w / 2.0 - self.r) + (rr * rr - dy * dy).sqrt();
        pixel_range(cx - half, cx + half)
    }

    fn bounds(&self) -> Rect {
        Rect::new(
            self.x.floor() as i32,
            self.y.floor() as i32,
            (self.w.ceil() as i32).max(0),
            (self.h.ceil() as i32).max(0),
        )
    }
}

/// Circle: centre and radius in continuous coordinates (the edge is at distance `r`).
pub(crate) struct Disc {
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
}

impl Cover for Disc {
    fn cov(&self, px: f32, py: f32) -> f32 {
        let d = ((px - self.cx).powi(2) + (py - self.cy).powi(2)).sqrt();
        (self.r + 0.5 - d).clamp(0.0, 1.0)
    }

    fn solid(&self, yc: f32) -> Option<(i32, i32)> {
        let rr = self.r - 0.5;
        let dy = yc - self.cy;
        if rr <= 0.0 || dy * dy > rr * rr {
            return None;
        }
        let half = (rr * rr - dy * dy).sqrt();
        pixel_range(self.cx - half, self.cx + half)
    }

    fn bounds(&self) -> Rect {
        let x0 = (self.cx - self.r - 1.0).floor() as i32;
        let y0 = (self.cy - self.r - 1.0).floor() as i32;
        let x1 = (self.cx + self.r + 1.0).ceil() as i32;
        let y1 = (self.cy + self.r + 1.0).ceil() as i32;
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// The solid span of a row, limited to `area` (an empty span at the right edge when there is none).
fn solid_in<S: Cover>(shape: &S, yc: f32, area: &Rect) -> (i32, i32) {
    match shape.solid(yc) {
        Some((a, b)) => {
            let (a, b) = (a.clamp(area.x, area.right()), b.clamp(area.x, area.right()));
            if b > a { (a, b) } else { (area.right(), area.right()) }
        }
        None => (area.right(), area.right()),
    }
}

pub(crate) fn fill_shape<S: Cover>(s: &mut Surf, shape: &S, c: Color) {
    let area = shape.bounds().clip(&s.clip);
    for y in area.y..area.bottom() {
        let yc = y as f32 + 0.5;
        let (sa, sb) = solid_in(shape, yc, &area);
        for x in area.x..sa {
            s.px(x, y, c, to_cov(shape.cov(x as f32 + 0.5, yc)));
        }
        s.span(y, sa, sb, c);
        for x in sb..area.right() {
            s.px(x, y, c, to_cov(shape.cov(x as f32 + 0.5, yc)));
        }
    }
}

/// `outer` minus `inner` (a ring or a rounded border).
pub(crate) fn ring_shape<O: Cover, I: Cover>(s: &mut Surf, outer: &O, inner: &I, c: Color) {
    let area = outer.bounds().clip(&s.clip);
    let ib = inner.bounds();
    for y in area.y..area.bottom() {
        let yc = y as f32 + 0.5;
        if y < ib.y || y >= ib.bottom() {
            // above or below the inner shape: just the outer shape's row
            let (sa, sb) = solid_in(outer, yc, &area);
            for x in area.x..sa {
                s.px(x, y, c, to_cov(outer.cov(x as f32 + 0.5, yc)));
            }
            s.span(y, sa, sb, c);
            for x in sb..area.right() {
                s.px(x, y, c, to_cov(outer.cov(x as f32 + 0.5, yc)));
            }
            continue;
        }
        let (ia, iz) = solid_in(inner, yc, &area);
        let mut at = |x: i32| {
            let fx = x as f32 + 0.5;
            let v = outer.cov(fx, yc) * (1.0 - inner.cov(fx, yc));
            s.px(x, y, c, to_cov(v));
        };
        for x in area.x..ia {
            at(x);
        }
        for x in iz..area.right() {
            at(x);
        }
    }
}
