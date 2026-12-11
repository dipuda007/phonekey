//! Images: PNG decoding/encoding and smooth scaling (pygame.image.load, transform.smoothscale).

use tiny_skia::{IntSize, Pixmap};

/// A decoded picture: premultiplied RGBA8, ready to blit.
#[derive(Clone)]
pub struct Image {
    pub(crate) pm: Pixmap,
}

impl Image {
    /// A transparent image.
    pub fn new(w: u32, h: u32) -> Image {
        Image { pm: Pixmap::new(w.max(1), h.max(1)).expect("image size") }
    }

    /// Decode a PNG (any colour type and depth; the result is RGBA).
    pub fn from_png(bytes: &[u8]) -> Result<Image, String> {
        let mut dec = png::Decoder::new(bytes);
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().map_err(|e| format!("bad PNG: {e}"))?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| format!("bad PNG: {e}"))?;
        let (w, h) = (info.width, info.height);
        if w == 0 || h == 0 {
            return Err("bad PNG: empty image".into());
        }
        let n = (w * h) as usize;
        let mut rgba = Vec::with_capacity(n * 4);
        let src = &buf[..info.buffer_size()];
        match info.color_type {
            png::ColorType::Rgba => rgba.extend_from_slice(&src[..n * 4]),
            png::ColorType::Rgb => {
                for p in src[..n * 3].chunks_exact(3) {
                    rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in &src[..n] {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for p in src[..n * 2].chunks_exact(2) {
                    rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
                }
            }
            png::ColorType::Indexed => return Err("bad PNG: palette was not expanded".into()),
        }
        Ok(Image::from_rgba(w, h, rgba))
    }

    /// An image from straight (not premultiplied) RGBA bytes, `w * h * 4` of them.
    pub fn from_rgba(w: u32, h: u32, mut rgba: Vec<u8>) -> Image {
        assert_eq!(rgba.len(), (w * h * 4) as usize, "RGBA data size");
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 255 {
                p[0] = super::shapes::mul255(p[0] as u32, a) as u8;
                p[1] = super::shapes::mul255(p[1] as u32, a) as u8;
                p[2] = super::shapes::mul255(p[2] as u32, a) as u8;
            }
        }
        let pm = Pixmap::from_vec(rgba, IntSize::from_wh(w, h).expect("image size")).expect("pixmap");
        Image { pm }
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

    /// Premultiplied RGBA bytes, row by row.
    pub fn data(&self) -> &[u8] {
        self.pm.data()
    }

    /// Smooth (area-averaging when shrinking, bilinear when growing) scaling to `w` x `h`,
    /// like `pygame.transform.smoothscale`. Slow for big pictures: keep the result.
    pub fn smoothscale(&self, w: u32, h: u32) -> Image {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.pm.width(), self.pm.height()) {
            return self.clone();
        }
        let out = resample(self.pm.data(), self.pm.width() as usize, self.pm.height() as usize, w as usize, h as usize);
        let pm = Pixmap::from_vec(out, IntSize::from_wh(w, h).expect("size")).expect("pixmap");
        Image { pm }
    }

    /// Straight (not premultiplied) RGBA bytes, `width * height * 4` of them.
    pub fn to_rgba(&self) -> Vec<u8> {
        unpremultiply(self.pm.data())
    }

    /// Encode as PNG (straight alpha).
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        encode_png(self.pm.width(), self.pm.height(), self.pm.data())
    }
}

/// Premultiplied RGBA bytes to straight (not premultiplied) RGBA bytes.
pub(crate) fn unpremultiply(premul: &[u8]) -> Vec<u8> {
    let mut straight = Vec::with_capacity(premul.len());
    for p in premul.chunks_exact(4) {
        let a = p[3] as u32;
        if a == 0 || a == 255 {
            straight.extend_from_slice(p);
        } else {
            let un = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
            straight.extend_from_slice(&[un(p[0]), un(p[1]), un(p[2]), p[3]]);
        }
    }
    straight
}

/// Encode premultiplied RGBA bytes as an RGBA PNG.
pub(crate) fn encode_png(w: u32, h: u32, premul: &[u8]) -> Result<Vec<u8>, String> {
    let straight = unpremultiply(premul);
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&straight).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Weights for one output index: (first source index, weights).
fn axis_weights(src: usize, dst: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = src as f32 / dst as f32;
    let support = scale.max(1.0); // source pixels each side of the centre
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale - 0.5;
            let lo = ((center - support).ceil().max(0.0)) as usize;
            let hi = (((center + support).floor()) as isize).clamp(0, src as isize - 1) as usize;
            let mut ws: Vec<f32> = (lo..=hi.max(lo)).map(|j| (1.0 - (j as f32 - center).abs() / support).max(0.0)).collect();
            let sum: f32 = ws.iter().sum();
            if sum <= 0.0 {
                // nothing in range (tiny sources): nearest pixel
                let j = (center.round().max(0.0) as usize).min(src - 1);
                return (j, vec![1.0]);
            }
            for w in &mut ws {
                *w /= sum;
            }
            (lo.min(src - 1), ws)
        })
        .collect()
}

fn resample(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let xw = axis_weights(sw, dw);
    let yw = axis_weights(sh, dh);
    // horizontal pass: sh rows of dw pixels, f32 per channel
    let mut mid = vec![0f32; dw * sh * 4];
    for y in 0..sh {
        let row = &src[y * sw * 4..(y + 1) * sw * 4];
        let orow = &mut mid[y * dw * 4..(y + 1) * dw * 4];
        for (x, (first, ws)) in xw.iter().enumerate() {
            let mut acc = [0f32; 4];
            for (k, w) in ws.iter().enumerate() {
                let p = &row[(first + k) * 4..(first + k) * 4 + 4];
                acc[0] += p[0] as f32 * w;
                acc[1] += p[1] as f32 * w;
                acc[2] += p[2] as f32 * w;
                acc[3] += p[3] as f32 * w;
            }
            orow[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
    }
    // vertical pass
    let mut out = vec![0u8; dw * dh * 4];
    let mut acc = vec![0f32; dw * 4];
    for (y, (first, ws)) in yw.iter().enumerate() {
        acc.iter_mut().for_each(|v| *v = 0.0);
        for (k, w) in ws.iter().enumerate() {
            let row = &mid[(first + k) * dw * 4..(first + k + 1) * dw * 4];
            for (a, v) in acc.iter_mut().zip(row) {
                *a += v * w;
            }
        }
        let orow = &mut out[y * dw * 4..(y + 1) * dw * 4];
        for (o, a) in orow.iter_mut().zip(&acc) {
            *o = (a + 0.5) as u8;
        }
    }
    // keep premultiplied data valid after rounding
    for p in out.chunks_exact_mut(4) {
        let a = p[3];
        p[0] = p[0].min(a);
        p[1] = p[1].min(a);
        p[2] = p[2].min(a);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip_and_scale() {
        let mut rgba = Vec::new();
        for y in 0..4u8 {
            for x in 0..6u8 {
                rgba.extend_from_slice(&[x * 40, y * 60, 100, 255]);
            }
        }
        let img = Image::from_rgba(6, 4, rgba.clone());
        let png = img.to_png().unwrap();
        let back = Image::from_png(&png).unwrap();
        assert_eq!(back.size(), (6, 4));
        assert_eq!(back.data(), &rgba[..]);
        let small = back.smoothscale(3, 2);
        assert_eq!(small.size(), (3, 2));
        assert!(small.data().chunks_exact(4).all(|p| p[3] == 255));
        let big = back.smoothscale(12, 8);
        assert_eq!(big.size(), (12, 8));
    }

    #[test]
    fn downscale_averages() {
        // a 2x2 checker of black and white shrunk to 1x1 is grey
        let rgba = vec![0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255];
        let g = Image::from_rgba(2, 2, rgba).smoothscale(1, 1);
        let v = g.data()[0] as i32;
        assert!((v - 128).abs() <= 2, "{v}");
    }

    #[test]
    fn bad_png_is_an_error() {
        assert!(Image::from_png(b"not a png").is_err());
    }
}
