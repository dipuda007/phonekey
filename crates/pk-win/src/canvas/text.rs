//! Text: Windows fonts through fontdue, with a glyph cache.
//!
//! ui.py asks pygame for `SysFont("segoeui,arial,helvetica", px, bold=bold)`: Segoe UI from
//! C:\Windows\Fonts, else Arial. Glyphs missing there fall back to Arial / Segoe UI Symbol.
//! Like FreeType's hinted metrics, every glyph advances by a whole number of pixels, and the font's `kern`
//! table is applied (whole pixels) like SDL_ttf does.
//!
//! v22 (new look): regular text is the real Segoe UI Regular (`segoeui.ttf`), not Segoe UI Light (which
//! pygame's SysFont picked by mistake, and v21 copied). Three weights exist: Regular, Semibold
//! (`seguisb.ttf`) and Bold (`segoeuib.ttf`). There is also a monospace face (Cascadia Mono, else
//! Consolas) and the icon font (Segoe Fluent Icons `SegoeIcons.ttf`, else Segoe MDL2 Assets
//! `segmdl2.ttf`), and an option to give every digit the advance of "0" (tabular figures: numbers that
//! change do not make their neighbours jitter; fontdue cannot select the font's own `tnum` feature).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// One rasterized glyph: a coverage bitmap and where it sits relative to the pen and baseline.
pub(crate) struct Glyph {
    pub xmin: i32,
    /// Distance of the bitmap's bottom edge above the baseline (negative: below it).
    pub ymin: i32,
    pub w: usize,
    pub h: usize,
    pub advance: i32,
    pub bitmap: Vec<u8>,
    /// index of the face the glyph came from (kerning only works inside one face)
    pub face: usize,
}

/// The weights of the UI text face (Segoe UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Semibold,
    Bold,
}

/// Where a glyph's ink is, relative to the pen and the baseline (what [`Font::glyph_bounds`] says).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphBounds {
    pub xmin: i32,
    /// distance of the ink's bottom edge above the baseline (negative: below it)
    pub ymin: i32,
    pub w: i32,
    pub h: i32,
    pub advance: i32,
}

pub struct Font {
    faces: Vec<Arc<fontdue::Font>>,
    tabular: bool,
    px: f32,
    ascent: i32,
    height: i32,
    linesize: i32,
    cache: Mutex<HashMap<char, Arc<Glyph>>>,
}

fn fonts_dir() -> PathBuf {
    let win = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot"));
    PathBuf::from(win.unwrap_or_else(|| "C:\\Windows".into())).join("Fonts")
}

/// Parsed font files, shared by every `Font` (parsing Segoe UI takes a few milliseconds).
fn load_face(path: &Path) -> Option<Arc<fontdue::Font>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<fontdue::Font>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().ok()?;
    if let Some(f) = cache.get(path) {
        return f.clone();
    }
    let face = std::fs::read(path)
        .ok()
        .and_then(|bytes| fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok())
        .map(Arc::new);
    cache.insert(path.to_path_buf(), face.clone());
    face
}

impl Font {
    /// Segoe UI (else Arial) at `size_px` pixels per em, regular or bold. When no Windows font
    /// can be read the text is blank but still has a plausible size.
    pub fn load(size_px: u32, bold: bool) -> Font {
        Font::load_weight(size_px, if bold { Weight::Bold } else { Weight::Regular })
    }

    /// Segoe UI in one of its three weights (Arial and Segoe UI Symbol fill in missing glyphs).
    pub fn load_weight(size_px: u32, weight: Weight) -> Font {
        let names: &[&str] = match weight {
            Weight::Regular => &["segoeui.ttf", "arial.ttf", "seguisym.ttf"],
            Weight::Semibold => &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf", "seguisym.ttf", "segoeui.ttf"],
            Weight::Bold => &["segoeuib.ttf", "arialbd.ttf", "seguisym.ttf", "segoeui.ttf"],
        };
        Font::load_stack(names, size_px)
    }

    /// Cascadia Mono, else Consolas, else Courier New (with Segoe UI for what they lack).
    pub fn load_mono(size_px: u32) -> Font {
        Font::load_stack(&["CascadiaMono.ttf", "consola.ttf", "cour.ttf", "segoeui.ttf"], size_px)
    }

    /// The icon font: Segoe Fluent Icons (Windows 11), else Segoe MDL2 Assets (Windows 10). The glyphs sit in
    /// the private use area (U+E700 and up); `crate::canvas::Font::has_glyph` tells whether one exists.
    pub fn load_icons(size_px: u32) -> Font {
        Font::load_stack(&["SegoeIcons.ttf", "segmdl2.ttf"], size_px)
    }

    /// The first of `names` (files in C:\Windows\Fonts) that loads is the main face; the others fill in glyphs
    /// it lacks. When nothing loads the text is blank but has a plausible size.
    pub fn load_stack(names: &[&str], size_px: u32) -> Font {
        let dir = fonts_dir();
        let faces: Vec<_> = names.iter().filter_map(|n| load_face(&dir.join(n))).collect();
        if faces.is_empty() {
            log::warn!(target: "phonekey.win", "no Windows font found in {}; text will be blank", dir.display());
        }
        Font::from_faces(faces, size_px)
    }

    /// Every ASCII digit gets the advance of "0" and is centred in that cell: numbers that change
    /// (ms, fps, %) keep their width and do not jitter. (Segoe UI's own digits are tabular already; this makes
    /// it so for any face.)
    pub fn tabular_digits(self) -> Font {
        Font { tabular: true, cache: Mutex::new(HashMap::new()), ..self }
    }

    /// Does any face of this font have a glyph for `c` (not just the "missing glyph" box)?
    pub fn has_glyph(&self, c: char) -> bool {
        self.faces.iter().any(|f| f.lookup_glyph_index(c) != 0)
    }

    /// Where the ink of `c` is (None when no face has the glyph). For centring icons by their ink.
    pub fn glyph_bounds(&self, c: char) -> Option<GlyphBounds> {
        if !self.has_glyph(c) {
            return None;
        }
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };
        let g = cache.entry(c).or_insert_with(|| Arc::new(self.rasterize(c))).clone();
        Some(GlyphBounds { xmin: g.xmin, ymin: g.ymin, w: g.w as i32, h: g.h as i32, advance: g.advance })
    }

    /// How many pixels of `c` have any coverage (0 for a blank or missing glyph).
    pub fn glyph_ink(&self, c: char) -> usize {
        if !self.has_glyph(c) {
            return 0;
        }
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };
        let g = cache.entry(c).or_insert_with(|| Arc::new(self.rasterize(c))).clone();
        g.bitmap.iter().filter(|v| **v != 0).count()
    }

    /// A font from one TTF/OTF file.
    pub fn load_file(path: &Path, size_px: u32) -> Result<Font, String> {
        let face = load_face(path).ok_or_else(|| format!("cannot load font {}", path.display()))?;
        Ok(Font::from_faces(vec![face], size_px))
    }

    fn from_faces(faces: Vec<Arc<fontdue::Font>>, size_px: u32) -> Font {
        let px = size_px.max(1) as f32;
        let (ascent, height, linesize) = match faces.first().and_then(|f| f.horizontal_line_metrics(px)) {
            Some(m) => {
                // SDL_ttf: ascent is the rounded-up ascender, the height the rounded-up ascender + descender
                let a = m.ascent.ceil() as i32;
                let h = (m.ascent - m.descent).ceil() as i32;
                (a, h, (m.new_line_size.ceil() as i32).max(h))
            }
            None => {
                let a = (px * 0.95).ceil() as i32;
                (a, (px * 1.25).ceil() as i32, (px * 1.3).ceil() as i32)
            }
        };
        Font { faces, tabular: false, px, ascent, height, linesize, cache: Mutex::new(HashMap::new()) }
    }

    /// Pixels per em this font was loaded with.
    pub fn size_px(&self) -> u32 {
        self.px as u32
    }
    /// Height of a line of text (pygame `Font.get_height()`, also the height `size()` gives).
    pub fn height(&self) -> i32 {
        self.height
    }
    /// Distance from the top of the text to its baseline.
    pub fn ascent(&self) -> i32 {
        self.ascent
    }
    /// Line to line distance (pygame `Font.get_linesize()`).
    pub fn linesize(&self) -> i32 {
        self.linesize
    }

    fn rasterize(&self, c: char) -> Glyph {
        let mut g = self.rasterize_plain(c);
        if self.tabular && c.is_ascii_digit() && c != '0' {
            // the cell of "0": the glyph is centred in it
            let zero = self.rasterize_plain('0');
            g.xmin += (zero.advance - g.advance).div_euclid(2);
            g.advance = zero.advance;
        }
        g
    }

    fn rasterize_plain(&self, c: char) -> Glyph {
        let at = self.faces.iter().position(|f| f.lookup_glyph_index(c) != 0).or(if self.faces.is_empty() { None } else { Some(0) });
        match at.map(|i| (i, &self.faces[i])) {
            Some((i, f)) => {
                let (m, bitmap) = f.rasterize(c, self.px);
                Glyph {
                    xmin: m.xmin,
                    ymin: m.ymin,
                    w: m.width,
                    h: m.height,
                    advance: m.advance_width.round() as i32,
                    bitmap,
                    face: i,
                }
            }
            None => Glyph { xmin: 0, ymin: 0, w: 0, h: 0, advance: (self.px * 0.55).round() as i32, bitmap: Vec::new(), face: 0 },
        }
    }

    /// Call `f(glyph, pen_x)` for every printable character of `s` (pen_x counts from the start).
    /// The cache is locked once for the whole string.
    pub(crate) fn layout(&self, s: &str, mut f: impl FnMut(&Glyph, i32)) {
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };
        let mut pen = 0;
        let mut prev: Option<(char, usize)> = None;
        for c in s.chars() {
            if c.is_control() {
                continue;
            }
            let g = cache.entry(c).or_insert_with(|| Arc::new(self.rasterize(c))).clone();
            if let Some((p, face)) = prev
                && face == g.face
                // the font's kern table, grid-fitted to whole pixels (FreeType rounds halves up)
                && let Some(k) = self.faces.get(face).and_then(|ft| ft.horizontal_kern(p, c, self.px))
            {
                pen += (k + 0.5).floor() as i32;
            }
            f(&g, pen);
            pen += g.advance;
            prev = Some((c, g.face));
        }
    }

    /// (width, height) of `s` in pixels, like pygame `Font.size()`.
    pub fn size(&self, s: &str) -> (i32, i32) {
        let mut w = 0;
        self.layout(s, |g, pen| w = pen + g.advance);
        (w, self.height)
    }

    /// Width of `s` in pixels.
    pub fn width(&self, s: &str) -> i32 {
        self.size(s).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_grow_with_text_and_px() {
        let f = Font::load(13, false);
        let (w1, h1) = f.size("Hello");
        let (w2, _) = f.size("Hello world");
        assert!(w1 > 0 && w2 > w1);
        assert!((13..30).contains(&h1), "{h1}");
        assert_eq!(f.size(""), (0, h1));
        let big = Font::load(26, false);
        assert!(big.size("Hello").0 > w1);
        assert!(f.linesize() >= f.height());
        let bold = Font::load(13, true);
        assert!(bold.size("Hello").0 >= w1);
    }

    #[test]
    fn weights_differ_and_regular_is_not_light() {
        let (r, sb, b) = (
            Font::load_weight(13, Weight::Regular),
            Font::load_weight(13, Weight::Semibold),
            Font::load_weight(13, Weight::Bold),
        );
        let s = "Mouse look sensitivity";
        let (wr, ws, wb) = (r.width(s), sb.width(s), b.width(s));
        assert!(wr > 0 && ws >= wr && wb >= ws, "{wr} {ws} {wb}");
        assert!(ws > wr || wb > ws, "the weights are different faces");
        // the same face as load(.., false)
        assert_eq!(Font::load(13, false).width(s), wr);
    }

    #[test]
    fn tabular_digits_share_one_advance() {
        let plain = Font::load_weight(13, Weight::Regular);
        let tab = Font::load_weight(13, Weight::Regular).tabular_digits();
        let zero = tab.width("0");
        for d in '0'..='9' {
            assert_eq!(tab.width(&d.to_string()), zero, "digit {d}");
        }
        assert_eq!(tab.width("1111"), tab.width("0000"));
        // letters are untouched
        assert_eq!(plain.width("abc"), tab.width("abc"));
    }

    #[test]
    fn mono_is_monospaced() {
        let m = Font::load_mono(12);
        assert_eq!(m.width("iiii"), m.width("MMMM"));
        assert!(m.width("0") > 0);
    }

    #[test]
    fn icon_font_has_the_common_glyphs() {
        let f = Font::load_icons(16);
        for code in [0xE710u32, 0xE711, 0xE73E, 0xE713] {
            let c = char::from_u32(code).unwrap();
            assert!(f.has_glyph(c), "{code:X}");
            assert!(f.glyph_ink(c) > 5, "{code:X}");
            let b = f.glyph_bounds(c).unwrap();
            assert!(b.w > 4 && b.h > 4, "{b:?}");
        }
        assert_eq!(f.glyph_ink('A'), 0, "not an icon font: no 'A'");
    }

    #[test]
    fn symbols_used_by_the_ui_have_width() {
        let f = Font::load(15, true);
        for s in ["\u{2212}", "+", "\u{2039}", "\u{203a}", "\u{00b7}", "\u{25cf}", "\u{00d7}"] {
            assert!(f.size(s).0 > 0, "{s:?}");
        }
    }
}
