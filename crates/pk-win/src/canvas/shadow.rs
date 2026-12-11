//! Soft shadows for floating layers (popovers, toasts, modals): a rounded rectangle blurred into a
//! translucent canvas, made once and blitted (cache it: the blur costs a few milliseconds for a big card).

use super::{Canvas, Color, Rect};

impl Canvas {
    /// A shadow of a `w` x `h` rounded rectangle (corner radius `radius`) in `color` (its alpha is the peak
    /// opacity), blurred by about `blur` pixels. The canvas is `2 * blur` bigger than the rectangle in each
    /// direction: blit it at (rect.x - blur, rect.y - blur + offset).
    pub fn shadow(w: i32, h: i32, radius: i32, blur: i32, color: Color) -> Canvas {
        let blur = blur.max(1);
        let (cw, ch) = (w.max(1) + 2 * blur, h.max(1) + 2 * blur);
        let mut mask = Canvas::new(cw, ch);
        mask.rect(Rect::new(blur, blur, w.max(1), h.max(1)), Color::WHITE, 0, radius);
        // alpha channel of the mask as bytes
        let mut a: Vec<u8> = mask.data().chunks_exact(4).map(|p| p[3]).collect();
        // three box blurs approximate a gaussian; the box radius is a third of the blur (sigma ~ blur / 2)
        let r = (blur as f32 / 3.0).ceil().max(1.0) as usize;
        let (cw_u, ch_u) = (cw as usize, ch as usize);
        let mut tmp = vec![0u8; a.len()];
        for _ in 0..3 {
            box_blur(&a, &mut tmp, cw_u, ch_u, r, true);
            box_blur(&tmp, &mut a, cw_u, ch_u, r, false);
        }
        let mut out = Canvas::new(cw, ch);
        let peak = color.a as u32;
        for (d, v) in out.pm.data_mut().chunks_exact_mut(4).zip(a.iter()) {
            let al = (*v as u32 * peak + 127) / 255;
            d[0] = ((color.r as u32 * al + 127) / 255) as u8;
            d[1] = ((color.g as u32 * al + 127) / 255) as u8;
            d[2] = ((color.b as u32 * al + 127) / 255) as u8;
            d[3] = al as u8;
        }
        out
    }

    /// A smoothly scaled copy (`k` 0.96 shrinks a popover a little while it appears).
    pub fn scaled(&self, k: f32) -> Canvas {
        let w = (self.width() as f32 * k).round().max(1.0) as u32;
        let h = (self.height() as f32 * k).round().max(1.0) as u32;
        let img = self.to_image().smoothscale(w, h);
        Canvas { clip: Rect::new(0, 0, w as i32, h as i32), pm: img.pm, mask: None, replace: false }
    }

    /// Copy `src` over this canvas as it is (a memory copy, no blending, the clip is ignored) when both have the same
    /// size: a cached background that is drawn on again. False, and nothing done, for another size.
    pub fn copy_from(&mut self, src: &Canvas) -> bool {
        if self.size() != src.size() {
            return false;
        }
        self.pm.data_mut().copy_from_slice(src.pm.data());
        true
    }

    /// Like [`Canvas::blit_canvas`], with the whole source faded by `alpha` (0 = invisible, 255 = as it is).
    pub fn blit_canvas_alpha(&mut self, src: &Canvas, x: i32, y: i32, alpha: u8) {
        if alpha == 255 {
            self.blit_canvas(src, x, y);
            return;
        }
        if alpha == 0 {
            return;
        }
        let (sw, sh) = (src.width(), src.height());
        let r = Rect::new(x, y, sw, sh).clip(&self.clip);
        if r.is_empty() {
            return;
        }
        let al = alpha as u32;
        let dw = self.pm.width() as i32;
        let sdata = src.pm.data();
        let ddata = self.pm.data_mut();
        for yy in r.y..r.bottom() {
            for xx in r.x..r.right() {
                let so = (((yy - y) * sw + (xx - x)) * 4) as usize;
                let p = &sdata[so..so + 4];
                if p[3] == 0 {
                    continue;
                }
                let s = [
                    super::shapes::mul255(p[0] as u32, al),
                    super::shapes::mul255(p[1] as u32, al),
                    super::shapes::mul255(p[2] as u32, al),
                    super::shapes::mul255(p[3] as u32, al),
                ];
                let d = &mut ddata[((yy * dw + xx) * 4) as usize..][..4];
                super::shapes::blend_px(d, s);
            }
        }
    }
}

/// One box blur pass (horizontal or vertical), edges treated as transparent.
fn box_blur(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let n = (2 * r + 1) as u32;
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    for line in 0..lines {
        let mut sum: u32 = 0;
        for i in 0..=r.min(len - 1) {
            sum += src[idx(line, i)] as u32;
        }
        for i in 0..len {
            dst[idx(line, i)] = ((sum + n / 2) / n) as u8;
            if i + r + 1 < len {
                sum += src[idx(line, i + r + 1)] as u32;
            }
            if i >= r {
                sum -= src[idx(line, i - r)] as u32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_is_soft_and_centred() {
        let s = Canvas::shadow(60, 40, 8, 12, Color::rgba(0, 0, 0, 102));
        assert_eq!(s.size(), (84, 64));
        let mid = s.pixel(42, 32)[3];
        let edge = s.pixel(12, 32)[3];
        let outside = s.pixel(1, 32)[3];
        assert!((95..=102).contains(&mid), "{mid}");
        assert!(edge > 30 && edge < mid, "the edge is half way: {edge}");
        assert!(outside < 12, "{outside}");
    }

    #[test]
    fn faded_blit_scales_alpha() {
        let mut base = Canvas::new(4, 4);
        base.clear((0, 0, 0));
        let mut src = Canvas::new(4, 4);
        src.clear((255, 255, 255));
        base.blit_canvas_alpha(&src, 0, 0, 128);
        let p = base.pixel(1, 1);
        assert!((p[0] as i32 - 128).abs() <= 2 && p[3] == 255, "{p:?}");
        base.blit_canvas_alpha(&src, 0, 0, 0);
        base.clear((0, 0, 0));
        base.blit_canvas_alpha(&src, 0, 0, 255);
        assert_eq!(base.pixel(0, 0), [255, 255, 255, 255]);
    }
}
