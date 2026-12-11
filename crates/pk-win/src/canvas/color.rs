//! Colours: 8-bit RGBA, not premultiplied (like pygame's `(r, g, b, a)` tuples).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }
    /// The same colour with another alpha.
    pub const fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
}

impl From<(u8, u8, u8)> for Color {
    fn from(c: (u8, u8, u8)) -> Color {
        Color::rgb(c.0, c.1, c.2)
    }
}
impl From<(u8, u8, u8, u8)> for Color {
    fn from(c: (u8, u8, u8, u8)) -> Color {
        Color::rgba(c.0, c.1, c.2, c.3)
    }
}
impl From<[u8; 3]> for Color {
    fn from(c: [u8; 3]) -> Color {
        Color::rgb(c[0], c[1], c[2])
    }
}
impl From<[u8; 4]> for Color {
    fn from(c: [u8; 4]) -> Color {
        Color::rgba(c[0], c[1], c[2], c[3])
    }
}
