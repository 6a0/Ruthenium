//! Where a module stands on the screen.
//!
//! A placement is an anchor (a corner, the middle of an edge, or the centre), an offset
//! from it in GUI units, and a size factor. The module's own matching point (its
//! top-right corner for the top-right anchor, and so on) stands at the anchor plus the
//! offset: a module in a corner stays that far from the corner whatever the window's
//! size or the GUI scale, and one in the middle stays in the middle.

/// A rectangle in GUI units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Whether a point is in it; its right and bottom edges are not.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn centre(&self) -> [f32; 2] {
        [self.x + 0.5 * self.w, self.y + 0.5 * self.h]
    }

    /// Moved as little as it takes to be on a screen of this size; one larger than the
    /// screen starts at its top or left edge.
    pub fn kept_on(&self, screen: [f32; 2]) -> Rect {
        Rect {
            x: self.x.clamp(0.0, (screen[0] - self.w).max(0.0)),
            y: self.y.clamp(0.0, (screen[1] - self.h).max(0.0)),
            ..*self
        }
    }
}

/// The nine points of the screen a module is placed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Centre,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// Row by row, from the top left.
    pub const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::Top,
        Anchor::TopRight,
        Anchor::Left,
        Anchor::Centre,
        Anchor::Right,
        Anchor::BottomLeft,
        Anchor::Bottom,
        Anchor::BottomRight,
    ];

    /// Its name in a profile.
    pub fn key(self) -> &'static str {
        match self {
            Anchor::TopLeft => "top_left",
            Anchor::Top => "top",
            Anchor::TopRight => "top_right",
            Anchor::Left => "left",
            Anchor::Centre => "center",
            Anchor::Right => "right",
            Anchor::BottomLeft => "bottom_left",
            Anchor::Bottom => "bottom",
            Anchor::BottomRight => "bottom_right",
        }
    }

    pub fn parse(key: &str) -> Option<Anchor> {
        if key == "centre" {
            return Some(Anchor::Centre);
        }
        Anchor::ALL.into_iter().find(|a| a.key() == key)
    }

    /// How far across and down it is: 0, a half or 1 each. A module's own matching
    /// point is as far across and down the module.
    pub fn unit(self) -> [f32; 2] {
        let i = self as usize;
        [(i % 3) as f32 * 0.5, (i / 3) as f32 * 0.5]
    }

    /// The anchor of the ninth of the screen a point is in.
    pub fn of_point(point: [f32; 2], screen: [f32; 2]) -> Anchor {
        let third = |v: f32, size: f32| {
            if v < size / 3.0 {
                0
            } else if v < size * 2.0 / 3.0 {
                1
            } else {
                2
            }
        };
        Anchor::ALL[third(point[1], screen[1]) * 3 + third(point[0], screen[0])]
    }
}

/// The smallest and the largest a module can be made, and the editor's steps between.
pub const SCALE_MIN: f32 = 0.5;
pub const SCALE_MAX: f32 = 3.0;
pub const SCALE_STEP: f32 = 0.05;
pub const SCALE_FINE_STEP: f32 = 0.01;

/// See the module docs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub anchor: Anchor,
    /// From the anchor to the module's matching point, in GUI units.
    pub offset: [f32; 2],
    /// How many times its own size the module is drawn.
    pub scale: f32,
}

impl Placement {
    pub const fn new(anchor: Anchor, x: f32, y: f32) -> Placement {
        Placement {
            anchor,
            offset: [x, y],
            scale: 1.0,
        }
    }

    /// Where a module of `size` (at a scale of 1) is on a screen of `screen`.
    pub fn rect(&self, size: [f32; 2], screen: [f32; 2]) -> Rect {
        let u = self.anchor.unit();
        let (w, h) = (size[0] * self.scale, size[1] * self.scale);
        Rect {
            x: screen[0] * u[0] + self.offset[0] - u[0] * w,
            y: screen[1] * u[1] + self.offset[1] - u[1] * h,
            w,
            h,
        }
    }

    /// The placement that puts a module of `size` (at a scale of 1), drawn `scale` times
    /// as large, with its top left corner at `origin`: from the anchor of the ninth of
    /// the screen its centre is in.
    pub fn at(origin: [f32; 2], size: [f32; 2], scale: f32, screen: [f32; 2]) -> Placement {
        let (w, h) = (size[0] * scale, size[1] * scale);
        let centre = [origin[0] + 0.5 * w, origin[1] + 0.5 * h];
        let anchor = Anchor::of_point(centre, screen);
        let u = anchor.unit();
        Placement {
            anchor,
            offset: [
                origin[0] + u[0] * w - screen[0] * u[0],
                origin[1] + u[1] * h - screen[1] * u[1],
            ],
            scale,
        }
    }

    /// The same with another size factor, kept within what a module may have: the
    /// module's matching point stays where it is.
    pub fn scaled_to(&self, scale: f32) -> Placement {
        Placement {
            scale: clamp_scale(scale),
            ..*self
        }
    }
}

/// A size factor a module may have: between the least and the most, in hundredths.
pub fn clamp_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    (scale.clamp(SCALE_MIN, SCALE_MAX) * 100.0).round() / 100.0
}

/// A length in GUI units on the nearest whole pixel, at `px` pixels a unit.
pub fn on_pixel(v: f32, px: f32) -> f32 {
    if px > 0.0 { (v * px).round() / px } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_are_the_ninths_of_the_screen() {
        let screen = [480.0, 270.0];
        assert_eq!(Anchor::of_point([10.0, 10.0], screen), Anchor::TopLeft);
        assert_eq!(Anchor::of_point([240.0, 10.0], screen), Anchor::Top);
        assert_eq!(Anchor::of_point([470.0, 135.0], screen), Anchor::Right);
        assert_eq!(Anchor::of_point([240.0, 135.0], screen), Anchor::Centre);
        assert_eq!(Anchor::of_point([0.0, 269.0], screen), Anchor::BottomLeft);
        assert_eq!(
            Anchor::of_point([479.0, 269.0], screen),
            Anchor::BottomRight
        );
        // The thirds' borders belong to the ninth after them.
        assert_eq!(Anchor::of_point([160.0, 90.0], screen), Anchor::Centre);
        assert_eq!(Anchor::of_point([159.9, 89.9], screen), Anchor::TopLeft);
        assert_eq!(Anchor::Top.unit(), [0.5, 0.0]);
        assert_eq!(Anchor::BottomRight.unit(), [1.0, 1.0]);
        for a in Anchor::ALL {
            assert_eq!(Anchor::parse(a.key()), Some(a));
        }
        assert_eq!(Anchor::parse("centre"), Some(Anchor::Centre));
        assert_eq!(Anchor::parse("middle"), None);
    }

    #[test]
    fn a_placement_is_where_it_was_made_for() {
        let screen = [480.0, 270.0];
        let size = [40.0, 12.0];
        for (origin, scale) in [
            ([4.0, 4.0], 1.0),
            ([436.0, 254.0], 1.0),
            ([220.0, 129.0], 1.0),
            ([300.0, 20.0], 1.5),
            ([10.0, 200.0], 0.5),
        ] {
            let p = Placement::at(origin, size, scale, screen);
            let r = p.rect(size, screen);
            assert!((r.x - origin[0]).abs() < 1e-4 && (r.y - origin[1]).abs() < 1e-4);
            assert_eq!((r.w, r.h), (40.0 * scale, 12.0 * scale));
        }
        // Each from the anchor of its ninth.
        let p = Placement::at([436.0, 254.0], size, 1.0, screen);
        assert_eq!((p.anchor, p.offset), (Anchor::BottomRight, [-4.0, -4.0]));
        let p = Placement::at([220.0, 4.0], size, 1.0, screen);
        assert_eq!((p.anchor, p.offset), (Anchor::Top, [0.0, 4.0]));
    }

    #[test]
    fn a_placement_keeps_its_place_on_another_screen() {
        let size = [40.0, 12.0];
        let corner = Placement::new(Anchor::BottomRight, -4.0, -4.0);
        let middle = Placement::new(Anchor::Top, 0.0, 6.0);
        for screen in [
            [480.0, 270.0],
            [640.0, 360.0],
            [320.0, 240.0],
            [1920.0, 1080.0],
        ] {
            let r = corner.rect(size, screen);
            assert_eq!(
                (screen[0] - r.right(), screen[1] - r.bottom()),
                (4.0, 4.0),
                "as far from its corner on {screen:?}"
            );
            let r = middle.rect(size, screen);
            assert_eq!((r.centre()[0], r.y), (screen[0] / 2.0, 6.0));
        }
        // Larger, it grows away from its anchor.
        let big = corner.scaled_to(2.0);
        let r = big.rect(size, [480.0, 270.0]);
        assert_eq!(
            (r.right(), r.bottom(), r.w, r.h),
            (476.0, 266.0, 80.0, 24.0)
        );
    }

    #[test]
    fn sizes_stay_within_bounds_and_rects_on_the_screen() {
        assert_eq!(clamp_scale(0.1), SCALE_MIN);
        assert_eq!(clamp_scale(9.0), SCALE_MAX);
        assert_eq!(clamp_scale(f32::NAN), 1.0);
        assert_eq!(clamp_scale(1.2549), 1.25);
        let screen = [320.0, 240.0];
        let off = Rect {
            x: 300.0,
            y: -5.0,
            w: 40.0,
            h: 12.0,
        };
        let on = off.kept_on(screen);
        assert_eq!((on.x, on.y), (280.0, 0.0));
        let wide = Rect {
            x: 50.0,
            y: 230.0,
            w: 400.0,
            h: 12.0,
        };
        assert_eq!(
            (wide.kept_on(screen).x, wide.kept_on(screen).y),
            (0.0, 228.0)
        );
        assert_eq!(on_pixel(10.3, 2.0), 10.5);
        assert_eq!(on_pixel(10.3, 1.0), 10.0);
        assert!(off.contains(300.0, -5.0) && !off.contains(340.0, 0.0));
    }
}
