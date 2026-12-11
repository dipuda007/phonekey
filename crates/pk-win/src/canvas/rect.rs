//! A small integer rectangle with pygame.Rect-like helpers.

/// Where a rectangle is anchored to a point (the keyword of `surf.get_rect(topleft=...)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    MidTop,
    MidBottom,
    MidLeft,
    MidRight,
    Center,
}

/// Integer rectangle: `x, y` is the top-left pixel, `w, h` the size (like pygame.Rect).
/// A point is inside when `x <= px < x + w` and `y <= py < y + h`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// A rectangle of size `w` x `h` placed so that `anchor` sits at `pos`
    /// (pygame: `Rect(0, 0, w, h)` then `r.<anchor> = pos`; centres use integer division like pygame).
    pub fn anchored(anchor: Anchor, pos: (i32, i32), w: i32, h: i32) -> Rect {
        let (px, py) = pos;
        let x = match anchor {
            Anchor::TopLeft | Anchor::BottomLeft | Anchor::MidLeft => px,
            Anchor::TopRight | Anchor::BottomRight | Anchor::MidRight => px - w,
            Anchor::MidTop | Anchor::MidBottom | Anchor::Center => px - w.div_euclid(2),
        };
        let y = match anchor {
            Anchor::TopLeft | Anchor::TopRight | Anchor::MidTop => py,
            Anchor::BottomLeft | Anchor::BottomRight | Anchor::MidBottom => py - h,
            Anchor::MidLeft | Anchor::MidRight | Anchor::Center => py - h.div_euclid(2),
        };
        Rect { x, y, w, h }
    }

    /// This rectangle moved so that `anchor` sits at `pos` (same size).
    pub fn with_anchor(&self, anchor: Anchor, pos: (i32, i32)) -> Rect {
        Rect::anchored(anchor, pos, self.w, self.h)
    }

    pub fn with_center(&self, pos: (i32, i32)) -> Rect {
        self.with_anchor(Anchor::Center, pos)
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn centerx(&self) -> i32 {
        self.x + self.w.div_euclid(2)
    }
    pub fn centery(&self) -> i32 {
        self.y + self.h.div_euclid(2)
    }
    pub fn center(&self) -> (i32, i32) {
        (self.centerx(), self.centery())
    }
    pub fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }
    pub fn topleft(&self) -> (i32, i32) {
        (self.x, self.y)
    }
    pub fn topright(&self) -> (i32, i32) {
        (self.right(), self.y)
    }
    pub fn bottomleft(&self) -> (i32, i32) {
        (self.x, self.bottom())
    }
    pub fn bottomright(&self) -> (i32, i32) {
        (self.right(), self.bottom())
    }
    pub fn midtop(&self) -> (i32, i32) {
        (self.centerx(), self.y)
    }
    pub fn midbottom(&self) -> (i32, i32) {
        (self.centerx(), self.bottom())
    }
    pub fn midleft(&self) -> (i32, i32) {
        (self.x, self.centery())
    }
    pub fn midright(&self) -> (i32, i32) {
        (self.right(), self.centery())
    }

    /// True for a rectangle without area.
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// pygame `collidepoint`.
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    /// `contains` for a float point (pygame truncates floats to ints first).
    pub fn contains_f(&self, px: f64, py: f64) -> bool {
        self.contains(px as i32, py as i32)
    }

    /// pygame `colliderect`.
    pub fn colliderect(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// pygame `inflate(dx, dy)`: grows by `dx` x `dy` around the centre (C integer division, like pygame).
    pub fn inflate(&self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x - dx / 2, y: self.y - dy / 2, w: self.w + dx, h: self.h + dy }
    }

    /// pygame `move(dx, dy)`.
    pub fn move_by(&self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x + dx, y: self.y + dy, w: self.w, h: self.h }
    }

    /// The overlap of two rectangles (pygame `clip`); an empty rectangle when they do not overlap.
    pub fn clip(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 <= x0 || y1 <= y0 {
            Rect { x: x0, y: y0, w: 0, h: 0 }
        } else {
            Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
        }
    }

    /// The smallest rectangle holding both (pygame `union`).
    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    /// pygame `unionall`: the smallest rectangle holding this one and all of `others`.
    pub fn unionall(&self, others: &[Rect]) -> Rect {
        others.iter().fold(*self, |a, b| a.union(b))
    }
}

impl From<(i32, i32, i32, i32)> for Rect {
    fn from(t: (i32, i32, i32, i32)) -> Rect {
        Rect::new(t.0, t.1, t.2, t.3)
    }
}

impl From<Rect> for (i32, i32, i32, i32) {
    fn from(r: Rect) -> Self {
        (r.x, r.y, r.w, r.h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pygame_like_geometry() {
        let r = Rect::new(10, 20, 100, 50);
        assert_eq!(r.right(), 110);
        assert_eq!(r.bottom(), 70);
        assert_eq!(r.center(), (60, 45));
        assert!(r.contains(10, 20));
        assert!(!r.contains(110, 20));
        assert!(!r.contains(10, 70));
        assert_eq!(r.inflate(2, 2), Rect::new(9, 19, 102, 52));
        assert_eq!(r.inflate(3, 3), Rect::new(9, 19, 103, 53)); // C division: 3 / 2 == 1
        assert_eq!(r.move_by(-10, 5), Rect::new(0, 25, 100, 50));
    }

    #[test]
    fn anchors_like_get_rect() {
        let r = Rect::anchored(Anchor::Center, (100, 100), 41, 21);
        assert_eq!(r, Rect::new(80, 90, 41, 21));
        assert_eq!(r.center(), (100, 100));
        assert_eq!(Rect::anchored(Anchor::TopRight, (100, 10), 30, 20), Rect::new(70, 10, 30, 20));
        assert_eq!(Rect::anchored(Anchor::MidLeft, (5, 50), 30, 20), Rect::new(5, 40, 30, 20));
        assert_eq!(Rect::anchored(Anchor::MidBottom, (50, 50), 30, 20), Rect::new(35, 30, 30, 20));
    }

    #[test]
    fn clip_union_collide() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert!(a.colliderect(&b));
        assert!(!a.colliderect(&Rect::new(10, 0, 5, 5)));
        assert_eq!(a.clip(&b), Rect::new(5, 5, 5, 5));
        assert!(a.clip(&Rect::new(20, 20, 5, 5)).is_empty());
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert_eq!(a.unionall(&[b, Rect::new(-5, -5, 1, 1)]), Rect::new(-5, -5, 20, 20));
    }
}
