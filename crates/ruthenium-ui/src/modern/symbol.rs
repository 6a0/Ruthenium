//! The modules' symbols, drawn in the logo's manner: solid pieces leaning to the right as
//! the logo's strokes do, round at the upper left and the lower right corner and sharp
//! at the others, in the logo's crimson running to its orange from the upper left to the
//! lower right.
//!
//! They are drawn here, at start-up, from a few shapes each: nothing of them is in the
//! binary but this. [`SymbolSheet`] holds all of them side by side in one texture, each
//! level drawn at its own size (so a small symbol is as sharp as a large one).

/// What a module's slab shows for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Symbol {
    /// A dial with its needle: how fast the game runs.
    #[default]
    Gauge,
    /// Bars growing to the right: the connection.
    Signal,
    /// A mouse, its left button lit: clicks.
    Mouse,
    /// Four keys, one over three: the movement keys.
    Keys,
    /// Three axes from a corner, the third coming out of the page: a position.
    Axes,
    /// A potion bottle, its lower half full: the effects on the player.
    Effects,
    /// A chestplate: armour and what the hands hold.
    Armour,
    /// A speech bubble with its tail at the lower left: the chat.
    Chat,
    /// A name over a long bar, part filled: the boss bars.
    BossBar,
    /// Rows of a face and a name: the player list.
    PlayerList,
    /// A wedge opening to the right from an eye, its far side lighter: the field of
    /// view.
    Fov,
    /// A magnifying glass, a ring and its handle: zoom.
    Zoom,
    /// Four arms about a fainter middle: the crosshair.
    Crosshair,
    /// A cube's edges over its faintly filled front: the block overlay.
    Outline,
    /// An item lying flat on the ground, another falling to it: item physics.
    ItemPhysics,
    /// A cape with a curved neckline and flared hem.
    Capes,
    /// A server rack, each unit's light apart: the server's address.
    Server,
    /// A clock face: the time.
    Clock,
    /// A calendar page: the date.
    Calendar,
    /// An hourglass: time played.
    Hourglass,
    /// A pad with a dot: mouse movement.
    Trackpad,
    /// A title over rows of a name and a short score on a faint ground: the sidebar.
    Scoreboard,
    /// A partial ring with a tick mark: item cooldowns.
    Cooldown,
    /// Four item tiles in a grid: kit consumable counter.
    Kit,
    /// Layered frame with a lower shield and flame edge: first-person overlays.
    Overlays,
    /// Four-point impact burst: entity hit colour.
    HitColour,
    /// A wireframe box with an eye-height line: entity hitboxes.
    Hitboxes,
    /// A toggle switch pill: sprint and sneak toggle status.
    Toggle,
    /// A short caption bar above a wider hotbar strip: the action bar.
    ActionBar,
    /// A large title bar over a smaller subtitle bar: titles.
    Titles,
    /// Three chevrons pointing on, each larger than the last: hits in a row, the combo
    /// counter.
    Combo,
    /// Four short strokes about a faint crosshair, as an X: the hit indicator.
    HitMarker,
    /// A drumstick in a lighter rim, as the rim the module draws round the food icons:
    /// saturation.
    Saturation,
    /// A bulb on its threads, its rays about it: fullbright.
    Fullbright,
    /// A sun half over the horizon, its rays about it: the time of day.
    TimeOfDay,
    /// A cloud and the rain under it: the weather.
    Weather,
    /// A name tag over a head: nametags.
    Nametag,
    /// A name tag struck through: the nick hider.
    NickHider,
    /// A memory stick, its chips and its pins: memory.
    Memory,
    /// A stopwatch: the server's ticks a second.
    Tps,
    /// A framed picture before two more: resource packs.
    Packs,
    /// A box's lid over a grid of its slots, one of them holding something: a
    /// container's contents.
    ContainerPreview,
    /// A screen on its stand: the Video options.
    Display,
    /// A speaker and the sound coming from it, fainter the further: the Sound options.
    Sound,
    /// A figure with its arms held out: the Accessibility options.
    Person,
    /// A player's head, body, arms and legs: the Skin options.
    Skin,
    /// Two speech bubbles, the second behind and lighter: the Language options.
    Language,
    /// A globe, a ring with its meridian and equator: the Online options.
    Globe,
}

/// The sheet is this many cells wide and high.
const GRID: u32 = 7;
/// A cell's side in the largest level, and how many levels there are (down to cells of
/// four texels).
const CELL: u32 = 64;
const LEVELS: u32 = 5;
/// How far a piece leans to the right over its height (the logo's strokes: 10 degrees).
const SLANT: f32 = 0.18;
/// The logo's colours (sRGB), from the upper left to the lower right.
const CRIMSON: [f32; 3] = [207.0, 40.0, 70.0];
const ORANGE: [f32; 3] = [255.0, 160.0, 90.0];

/// A shape in a cell (0 to 1 both ways, y down), before it leans.
#[derive(Debug, Clone, Copy)]
enum Shape {
    Cape,
    /// A box `x0, y0, x1, y1` with corners of these radii: upper left, upper right,
    /// lower right, lower left.
    Bar([f32; 4], [f32; 4]),
    /// A line from a point to another, this thick, with round ends.
    Line([f32; 2], [f32; 2], f32),
    /// The upper half of a ring about a centre: its middle radius and its thickness.
    HalfRing([f32; 2], f32, f32),
    /// A whole ring about a centre: its middle radius and its thickness.
    Ring([f32; 2], f32, f32),
}

/// A shape and how opaque it is.
type Piece = (Shape, f32);

/// The logo's corners: round at the upper left and the lower right.
const fn leaf(r: f32) -> [f32; 4] {
    [r, 0.0, r, 0.0]
}

impl Shape {
    /// How far `p` is from the shape's edge: negative inside.
    fn distance(self, p: [f32; 2]) -> f32 {
        match self {
            Shape::Cape => {
                // A scooped neck, two tapered folds and a wind-swept hem.
                let [x, y] = p;
                let x = x - 0.53 + 0.07 * y * y;
                let side = x.abs() - 0.17 - 0.24 * y * y;
                let neck = 0.125 - x.hypot(y - 0.10);
                let hem = y - 0.83 - 0.055 * (x * 14.0).sin();
                let fold = 0.105 * (y - 0.52) - (x.abs() - 0.20 * y).abs();
                side.max(0.12 - y).max(neck).max(hem).max(fold)
            }
            Shape::Bar([x0, y0, x1, y1], radii) => {
                let half = [0.5 * (x1 - x0), 0.5 * (y1 - y0)];
                let d = [p[0] - 0.5 * (x0 + x1), p[1] - 0.5 * (y0 + y1)];
                let r = match (d[0] > 0.0, d[1] > 0.0) {
                    (false, false) => radii[0],
                    (true, false) => radii[1],
                    (true, true) => radii[2],
                    (false, true) => radii[3],
                };
                let q = [d[0].abs() - half[0] + r, d[1].abs() - half[1] + r];
                q[0].max(q[1]).min(0.0) + q[0].max(0.0).hypot(q[1].max(0.0)) - r
            }
            Shape::Line(a, b, width) => {
                let (ab, ap) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
                let along = (ap[0] * ab[0] + ap[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]);
                let t = along.clamp(0.0, 1.0);
                (ap[0] - t * ab[0]).hypot(ap[1] - t * ab[1]) - 0.5 * width
            }
            Shape::HalfRing(c, radius, width) => {
                let ring = ((p[0] - c[0]).hypot(p[1] - c[1]) - radius).abs() - 0.5 * width;
                ring.max(p[1] - c[1])
            }
            Shape::Ring(c, radius, width) => {
                ((p[0] - c[0]).hypot(p[1] - c[1]) - radius).abs() - 0.5 * width
            }
        }
    }
}

impl Symbol {
    /// Every symbol, in the sheet's order (row by row).
    pub const ALL: &'static [Symbol] = &[
        Symbol::Gauge,
        Symbol::Signal,
        Symbol::Mouse,
        Symbol::Keys,
        Symbol::Axes,
        Symbol::Effects,
        Symbol::Armour,
        Symbol::Chat,
        Symbol::BossBar,
        Symbol::PlayerList,
        Symbol::Fov,
        Symbol::Zoom,
        Symbol::Crosshair,
        Symbol::Outline,
        Symbol::ItemPhysics,
        Symbol::Capes,
        Symbol::Server,
        Symbol::Clock,
        Symbol::Calendar,
        Symbol::Hourglass,
        Symbol::Trackpad,
        Symbol::Scoreboard,
        Symbol::Cooldown,
        Symbol::Kit,
        Symbol::Overlays,
        Symbol::HitColour,
        Symbol::Hitboxes,
        Symbol::Toggle,
        Symbol::ActionBar,
        Symbol::Titles,
        Symbol::Combo,
        Symbol::HitMarker,
        Symbol::Saturation,
        Symbol::Fullbright,
        Symbol::TimeOfDay,
        Symbol::Weather,
        Symbol::Nametag,
        Symbol::NickHider,
        Symbol::Memory,
        Symbol::Tps,
        Symbol::Packs,
        Symbol::ContainerPreview,
        Symbol::Display,
        Symbol::Sound,
        Symbol::Person,
        Symbol::Skin,
        Symbol::Language,
        Symbol::Globe,
    ];

    /// Where the symbol is in the sheet: `u0, v0, u1, v1`.
    pub fn uv(self) -> [f32; 4] {
        let i = self as u32;
        let (col, row) = ((i % GRID) as f32, (i / GRID) as f32);
        let g = GRID as f32;
        [col / g, row / g, (col + 1.0) / g, (row + 1.0) / g]
    }

    fn pieces(self) -> Vec<Piece> {
        let bar = |x0: f32, y0: f32, x1: f32, y1: f32, radii: [f32; 4]| {
            (Shape::Bar([x0, y0, x1, y1], radii), 1.0)
        };
        match self {
            Symbol::Gauge => vec![
                (Shape::HalfRing([0.5, 0.72], 0.34, 0.14), 1.0),
                (Shape::Line([0.47, 0.74], [0.64, 0.5], 0.12), 1.0),
            ],
            Symbol::Signal => vec![
                bar(0.17, 0.58, 0.35, 0.84, leaf(0.08)),
                bar(0.41, 0.38, 0.59, 0.84, leaf(0.08)),
                bar(0.65, 0.16, 0.83, 0.84, leaf(0.08)),
            ],
            Symbol::Mouse => vec![
                bar(0.27, 0.14, 0.48, 0.44, [0.1, 0.0, 0.0, 0.0]),
                (
                    Shape::Bar([0.52, 0.14, 0.73, 0.44], [0.0, 0.08, 0.0, 0.0]),
                    0.42,
                ),
                bar(0.27, 0.48, 0.73, 0.86, [0.0, 0.0, 0.18, 0.06]),
            ],
            Symbol::Keys => vec![
                bar(0.375, 0.23, 0.625, 0.48, leaf(0.085)),
                bar(0.08, 0.525, 0.33, 0.775, leaf(0.085)),
                bar(0.375, 0.525, 0.625, 0.775, leaf(0.085)),
                bar(0.67, 0.525, 0.92, 0.775, leaf(0.085)),
            ],
            Symbol::Axes => vec![
                // Up and to the right from the corner, solid; towards the viewer, lighter.
                bar(0.4, 0.12, 0.53, 0.66, leaf(0.065)),
                bar(0.4, 0.53, 0.88, 0.66, leaf(0.065)),
                (Shape::Line([0.43, 0.63], [0.17, 0.87], 0.13), 0.55),
            ],
            Symbol::Effects => vec![
                // The cork, lighter; the neck; the empty part of the bottle, lighter, over
                // what fills it.
                (Shape::Bar([0.42, 0.1, 0.58, 0.18], leaf(0.03)), 0.55),
                bar(0.44, 0.19, 0.56, 0.36, [0.0; 4]),
                (
                    Shape::Bar([0.24, 0.36, 0.76, 0.57], [0.16, 0.0, 0.0, 0.0]),
                    0.42,
                ),
                bar(0.24, 0.6, 0.76, 0.88, [0.0, 0.0, 0.16, 0.0]),
            ],
            Symbol::Armour => vec![
                // Two shoulders, the body between and under them, a cut for the neck.
                bar(0.14, 0.14, 0.4, 0.44, leaf(0.08)),
                bar(0.6, 0.14, 0.86, 0.44, leaf(0.08)),
                bar(0.28, 0.3, 0.72, 0.86, leaf(0.12)),
            ],
            Symbol::Chat => vec![
                bar(0.14, 0.2, 0.86, 0.62, leaf(0.14)),
                (Shape::Line([0.3, 0.58], [0.2, 0.82], 0.13), 1.0),
            ],
            Symbol::BossBar => vec![
                // The name, the bar's ground lighter, what is left of it solid.
                bar(0.32, 0.3, 0.68, 0.4, leaf(0.05)),
                (Shape::Bar([0.1, 0.5, 0.9, 0.7], leaf(0.07)), 0.42),
                bar(0.1, 0.5, 0.6, 0.7, leaf(0.07)),
            ],
            Symbol::PlayerList => vec![
                bar(0.12, 0.2, 0.26, 0.34, leaf(0.05)),
                bar(0.31, 0.2, 0.88, 0.34, leaf(0.05)),
                bar(0.12, 0.43, 0.26, 0.57, leaf(0.05)),
                bar(0.31, 0.43, 0.76, 0.57, leaf(0.05)),
                bar(0.12, 0.66, 0.26, 0.8, leaf(0.05)),
                bar(0.31, 0.66, 0.82, 0.8, leaf(0.05)),
            ],
            Symbol::Fov => vec![
                // The eye, and the two edges of what it sees; the far side lighter.
                bar(0.12, 0.43, 0.26, 0.57, leaf(0.05)),
                (Shape::Line([0.3, 0.46], [0.84, 0.18], 0.11), 1.0),
                (Shape::Line([0.3, 0.54], [0.84, 0.82], 0.11), 1.0),
                (Shape::Line([0.86, 0.3], [0.86, 0.7], 0.08), 0.45),
            ],
            Symbol::Zoom => {
                // A ring of short strokes (their round ends close it), and the handle.
                let (c, r) = ([0.42, 0.42], 0.24);
                let at = |k: usize| {
                    let a = k as f32 * std::f32::consts::TAU / 16.0;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                };
                let mut pieces: Vec<Piece> = (0..16)
                    .map(|k| (Shape::Line(at(k), at(k + 1), 0.11), 1.0))
                    .collect();
                pieces.push((Shape::Line([0.6, 0.6], [0.82, 0.82], 0.15), 1.0));
                // The glass, faintly.
                pieces.push((Shape::Bar([0.3, 0.3, 0.54, 0.54], [0.12; 4]), 0.25));
                pieces
            }
            Symbol::Crosshair => vec![
                bar(0.435, 0.1, 0.565, 0.36, leaf(0.05)),
                bar(0.435, 0.64, 0.565, 0.9, leaf(0.05)),
                bar(0.1, 0.435, 0.36, 0.565, leaf(0.05)),
                bar(0.64, 0.435, 0.9, 0.565, leaf(0.05)),
                (Shape::Bar([0.45, 0.45, 0.55, 0.55], leaf(0.03)), 0.55),
            ],
            Symbol::Outline => {
                // The front face, and the back one up and to the right of it.
                let (f0, f1, back) = ([0.16, 0.38], [0.6, 0.82], 0.2);
                let edge = |a: [f32; 2], b: [f32; 2]| (Shape::Line(a, b, 0.075), 1.0);
                vec![
                    (Shape::Bar([f0[0], f0[1], f1[0], f1[1]], leaf(0.0)), 0.3),
                    edge([f0[0], f0[1]], [f1[0], f0[1]]),
                    edge([f1[0], f0[1]], [f1[0], f1[1]]),
                    edge([f1[0], f1[1]], [f0[0], f1[1]]),
                    edge([f0[0], f1[1]], [f0[0], f0[1]]),
                    edge([f0[0] + back, f0[1] - back], [f1[0] + back, f0[1] - back]),
                    edge([f1[0] + back, f0[1] - back], [f1[0] + back, f1[1] - back]),
                    edge([f0[0], f0[1]], [f0[0] + back, f0[1] - back]),
                    edge([f1[0], f0[1]], [f1[0] + back, f0[1] - back]),
                    edge([f1[0], f1[1]], [f1[0] + back, f1[1] - back]),
                ]
            }
            Symbol::Capes => vec![(Shape::Cape, 1.0)],
            Symbol::ItemPhysics => vec![
                // The ground, an item lying on it, and one falling (lighter).
                (Shape::Bar([0.1, 0.78, 0.9, 0.86], leaf(0.03)), 0.45),
                bar(0.16, 0.56, 0.78, 0.73, leaf(0.06)),
                (Shape::Line([0.46, 0.16], [0.66, 0.4], 0.15), 1.0),
            ],
            Symbol::Server => {
                // Three units of a rack, each with its light apart at the right.
                let mut v = Vec::new();
                for y in [0.17, 0.41, 0.65] {
                    v.push(bar(0.16, y, 0.63, y + 0.18, leaf(0.07)));
                    v.push((Shape::Bar([0.69, y + 0.05, 0.8, y + 0.13], leaf(0.04)), 0.6));
                }
                v
            }
            Symbol::Clock => {
                // A ring of short strokes, and two hands.
                let (c, r) = ([0.5, 0.5], 0.33);
                let at = |k: f32| {
                    let a = k * std::f32::consts::TAU / 20.0;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                };
                let mut v: Vec<Piece> = (0..20)
                    .map(|k| (Shape::Line(at(k as f32), at(k as f32 + 1.0), 0.1), 1.0))
                    .collect();
                v.push((Shape::Line(c, [0.5, 0.29], 0.09), 1.0));
                v.push((Shape::Line(c, [0.65, 0.58], 0.09), 1.0));
                v
            }
            Symbol::Calendar => {
                // A page: its binding over two rows of days, one of them today.
                let mut v = vec![bar(0.17, 0.17, 0.83, 0.37, leaf(0.07))];
                for (row, y) in [0.43, 0.63].into_iter().enumerate() {
                    for (col, x) in [0.17, 0.4, 0.63].into_iter().enumerate() {
                        let today = row == 1 && col == 1;
                        let shape = Shape::Bar([x, y, x + 0.2, y + 0.16], leaf(0.05));
                        v.push((shape, if today { 1.0 } else { 0.5 }));
                    }
                }
                v
            }
            Symbol::Hourglass => vec![
                // Its two ends, the glass crossing between, the sand run down.
                bar(0.2, 0.13, 0.8, 0.24, leaf(0.05)),
                bar(0.2, 0.76, 0.8, 0.87, leaf(0.05)),
                (Shape::Line([0.29, 0.27], [0.71, 0.73], 0.09), 1.0),
                (Shape::Line([0.71, 0.27], [0.29, 0.73], 0.09), 1.0),
                (Shape::Bar([0.38, 0.62, 0.62, 0.74], leaf(0.04)), 0.55),
            ],
            Symbol::Trackpad => {
                // The pad's frame, the dot thrown up and to the right, its trail fading.
                let mut v = vec![
                    bar(0.14, 0.16, 0.86, 0.24, leaf(0.06)),
                    bar(0.14, 0.76, 0.86, 0.84, leaf(0.06)),
                    bar(0.14, 0.16, 0.22, 0.84, leaf(0.06)),
                    bar(0.78, 0.16, 0.86, 0.84, leaf(0.06)),
                ];
                for (k, (x, y)) in [(0.35, 0.6), (0.44, 0.52), (0.54, 0.45)]
                    .into_iter()
                    .enumerate()
                {
                    let at = [x, y];
                    let dot = Shape::Line(at, [x + 1e-3, y], 0.05 + 0.025 * k as f32);
                    v.push((dot, 0.35 + 0.15 * k as f32));
                }
                v.push((Shape::Line([0.63, 0.39], [0.631, 0.39], 0.16), 1.0));
                v
            }
            Symbol::Scoreboard => {
                // The title over the ground faintly; three rows of a name and its score,
                // the scores lighter.
                let mut v = vec![
                    bar(0.3, 0.12, 0.7, 0.24, leaf(0.05)),
                    (Shape::Bar([0.14, 0.3, 0.86, 0.88], leaf(0.08)), 0.22),
                ];
                for (y, name) in [(0.37, 0.56), (0.55, 0.5), (0.73, 0.44)] {
                    v.push(bar(0.2, y, name, y + 0.09, leaf(0.04)));
                    v.push((Shape::Bar([0.66, y, 0.8, y + 0.09], leaf(0.04)), 0.6));
                }
                v
            }
            Symbol::Cooldown => {
                // A timer ring: the elapsed quarter lighter, the remaining three quarters
                // solid, with a tick hand pointing up-right.
                let (c, r) = ([0.5, 0.52], 0.31);
                let at = |k: usize| {
                    let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::TAU / 16.0;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                };
                let mut v: Vec<Piece> = (0..16)
                    .map(|k| {
                        let op = if k < 4 { 0.35 } else { 1.0 };
                        (Shape::Line(at(k), at(k + 1), 0.1), op)
                    })
                    .collect();
                v.push((Shape::Line(c, [0.5, 0.31], 0.09), 1.0));
                v.push(bar(0.39, 0.11, 0.61, 0.19, leaf(0.04)));
                v
            }
            Symbol::Kit => vec![
                // Four consumable slots in a 2x2 pouch, the lower-right one lighter.
                bar(0.16, 0.16, 0.46, 0.46, leaf(0.09)),
                bar(0.54, 0.16, 0.84, 0.46, leaf(0.09)),
                bar(0.16, 0.54, 0.46, 0.84, leaf(0.09)),
                (Shape::Bar([0.54, 0.54, 0.84, 0.84], leaf(0.09)), 0.55),
            ],
            Symbol::Overlays => vec![
                // A clear upper view frame with a lowered shield bar and subtle flame tabs.
                (Shape::Bar([0.14, 0.14, 0.86, 0.5], leaf(0.08)), 0.35),
                bar(0.14, 0.56, 0.52, 0.86, leaf(0.1)),
                bar(0.58, 0.64, 0.7, 0.86, leaf(0.05)),
                bar(0.74, 0.52, 0.86, 0.86, leaf(0.05)),
            ],
            Symbol::HitColour => vec![
                // A central flash square with four diagonal impact rays.
                bar(0.38, 0.38, 0.62, 0.62, leaf(0.07)),
                (Shape::Line([0.16, 0.16], [0.33, 0.33], 0.11), 1.0),
                (Shape::Line([0.84, 0.16], [0.67, 0.33], 0.11), 1.0),
                (Shape::Line([0.16, 0.84], [0.33, 0.67], 0.11), 1.0),
                (Shape::Line([0.84, 0.84], [0.67, 0.67], 0.11), 1.0),
            ],
            Symbol::Hitboxes => {
                // A tall entity wireframe box with an eye-height line and look arrow.
                let edge = |a: [f32; 2], b: [f32; 2]| (Shape::Line(a, b, 0.08), 1.0);
                vec![
                    edge([0.24, 0.14], [0.76, 0.14]),
                    edge([0.76, 0.14], [0.76, 0.86]),
                    edge([0.76, 0.86], [0.24, 0.86]),
                    edge([0.24, 0.86], [0.24, 0.14]),
                    (Shape::Line([0.26, 0.34], [0.74, 0.34], 0.07), 0.55),
                    (Shape::Line([0.5, 0.34], [0.84, 0.44], 0.08), 1.0),
                ]
            }
            Symbol::Toggle => vec![
                // A toggle switch track (lighter) with its solid knob at the right.
                (Shape::Bar([0.12, 0.24, 0.88, 0.76], [0.24; 4]), 0.42),
                bar(0.44, 0.28, 0.84, 0.72, [0.18; 4]),
            ],
            Symbol::ActionBar => vec![
                // The caption bar centred above a fainter hotbar strip.
                bar(0.16, 0.24, 0.84, 0.5, leaf(0.08)),
                (Shape::Bar([0.12, 0.62, 0.88, 0.78], leaf(0.06)), 0.45),
            ],
            Symbol::Titles => vec![
                // A tall main title bar over a narrower, lighter subtitle bar.
                bar(0.12, 0.24, 0.88, 0.5, leaf(0.09)),
                (Shape::Bar([0.26, 0.6, 0.74, 0.74], leaf(0.06)), 0.65),
            ],
            Symbol::Combo => {
                // Each chevron's back, how far it reaches on, and its half height.
                [(0.14, 0.14, 0.15), (0.38, 0.16, 0.23), (0.62, 0.18, 0.31)]
                    .into_iter()
                    .flat_map(|(x, reach, half)| {
                        let tip = [x + reach, 0.5];
                        [
                            (Shape::Line([x, 0.5 - half], tip, 0.12), 1.0),
                            (Shape::Line([x, 0.5 + half], tip, 0.12), 1.0),
                        ]
                    })
                    .collect()
            }
            Symbol::HitMarker => vec![
                (Shape::Line([0.16, 0.16], [0.36, 0.36], 0.13), 1.0),
                (Shape::Line([0.84, 0.16], [0.64, 0.36], 0.13), 1.0),
                (Shape::Line([0.16, 0.84], [0.36, 0.64], 0.13), 1.0),
                (Shape::Line([0.84, 0.84], [0.64, 0.64], 0.13), 1.0),
                // The crosshair under it, faintly.
                (Shape::Bar([0.46, 0.38, 0.54, 0.62], [0.0; 4]), 0.4),
                (Shape::Bar([0.38, 0.46, 0.62, 0.54], [0.0; 4]), 0.4),
            ],
            Symbol::Saturation => vec![
                // The meat, round at the logo's corners, in its rim; the bone out of it to
                // the lower right, and its two knuckles.
                (Shape::Bar([0.1, 0.1, 0.66, 0.62], leaf(0.24)), 0.42),
                bar(0.18, 0.18, 0.58, 0.54, leaf(0.18)),
                (Shape::Line([0.5, 0.48], [0.76, 0.74], 0.1), 1.0),
                (Shape::Line([0.7, 0.82], [0.71, 0.83], 0.14), 1.0),
                (Shape::Line([0.84, 0.68], [0.85, 0.69], 0.14), 1.0),
            ],
            Symbol::Fullbright => vec![
                // The bulb, its neck, two threads and its tip lighter; four rays about
                // it, lighter.
                bar(0.32, 0.14, 0.68, 0.52, leaf(0.17)),
                bar(0.4, 0.5, 0.6, 0.62, [0.0; 4]),
                (Shape::Line([0.39, 0.67], [0.61, 0.67], 0.06), 1.0),
                (Shape::Line([0.39, 0.75], [0.61, 0.75], 0.06), 1.0),
                (Shape::Bar([0.44, 0.8, 0.56, 0.87], leaf(0.03)), 0.6),
                (Shape::Line([0.12, 0.33], [0.22, 0.33], 0.08), 0.55),
                (Shape::Line([0.78, 0.33], [0.88, 0.33], 0.08), 0.55),
                (Shape::Line([0.2, 0.12], [0.26, 0.18], 0.08), 0.55),
                (Shape::Line([0.8, 0.12], [0.74, 0.18], 0.08), 0.55),
            ],
            Symbol::TimeOfDay => vec![
                // The sun, risen half over the horizon; its rays lighter.
                (Shape::HalfRing([0.5, 0.64], 0.1, 0.2), 1.0),
                bar(0.1, 0.68, 0.9, 0.78, leaf(0.05)),
                (Shape::Line([0.5, 0.14], [0.5, 0.26], 0.08), 0.6),
                (Shape::Line([0.22, 0.28], [0.29, 0.35], 0.08), 0.6),
                (Shape::Line([0.78, 0.28], [0.71, 0.35], 0.08), 0.6),
                (Shape::Line([0.1, 0.56], [0.2, 0.56], 0.08), 0.6),
                (Shape::Line([0.8, 0.56], [0.9, 0.56], 0.08), 0.6),
            ],
            Symbol::Weather => vec![
                // A cloud of three swells on a flat base; three strokes of rain lighter.
                bar(0.14, 0.38, 0.86, 0.58, leaf(0.1)),
                (Shape::Line([0.34, 0.38], [0.341, 0.38], 0.26), 1.0),
                (Shape::Line([0.57, 0.32], [0.571, 0.32], 0.32), 1.0),
                (Shape::Line([0.74, 0.42], [0.741, 0.42], 0.2), 1.0),
                (Shape::Line([0.3, 0.66], [0.25, 0.84], 0.08), 0.6),
                (Shape::Line([0.52, 0.66], [0.47, 0.84], 0.08), 0.6),
                (Shape::Line([0.74, 0.66], [0.69, 0.84], 0.08), 0.6),
            ],
            Symbol::Nametag => vec![
                // The tag's ground, lighter, with its two words; the head under it, and
                // its shoulders lighter.
                (Shape::Bar([0.12, 0.12, 0.88, 0.38], leaf(0.07)), 0.42),
                bar(0.2, 0.2, 0.56, 0.3, leaf(0.03)),
                bar(0.61, 0.2, 0.8, 0.3, leaf(0.03)),
                bar(0.35, 0.44, 0.65, 0.71, leaf(0.08)),
                (Shape::Bar([0.22, 0.74, 0.78, 0.88], leaf(0.07)), 0.6),
            ],
            Symbol::NickHider => vec![
                // The same tag, struck through.
                (Shape::Bar([0.12, 0.33, 0.88, 0.63], leaf(0.08)), 0.42),
                bar(0.2, 0.43, 0.54, 0.53, leaf(0.03)),
                bar(0.6, 0.43, 0.8, 0.53, leaf(0.03)),
                (Shape::Line([0.18, 0.8], [0.82, 0.16], 0.09), 1.0),
            ],
            Symbol::Memory => {
                // A memory stick: its board lighter, three chips on it, a row of pins
                // under it with the notch apart.
                let mut v = vec![(Shape::Bar([0.1, 0.26, 0.9, 0.64], leaf(0.07)), 0.42)];
                for x in [0.17, 0.42, 0.67] {
                    v.push(bar(x, 0.34, x + 0.16, 0.56, leaf(0.04)));
                }
                for x in [0.14, 0.27, 0.53, 0.66, 0.79] {
                    v.push(bar(x, 0.68, x + 0.07, 0.8, leaf(0.025)));
                }
                v
            }
            Symbol::Tps => {
                // A stopwatch: its ring of short strokes, the crown on its stem and a
                // button at its shoulder, four marks inside lighter, and the needle.
                let (c, r) = ([0.5, 0.57], 0.29);
                let at = |k: f32| {
                    let a = k * std::f32::consts::TAU / 20.0;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                };
                let mut v: Vec<Piece> = (0..20)
                    .map(|k| (Shape::Line(at(k as f32), at(k as f32 + 1.0), 0.09), 1.0))
                    .collect();
                v.push(bar(0.4, 0.1, 0.6, 0.18, leaf(0.04)));
                v.push((Shape::Line([0.5, 0.18], [0.5, 0.26], 0.07), 1.0));
                v.push((Shape::Line([0.75, 0.3], [0.8, 0.25], 0.09), 1.0));
                for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
                    let from = [c[0] + dx * 0.15, c[1] + dy * 0.15];
                    let to = [c[0] + dx * 0.2, c[1] + dy * 0.2];
                    v.push((Shape::Line(from, to, 0.06), 0.55));
                }
                v.push((Shape::Line(c, [0.63, 0.42], 0.08), 1.0));
                v
            }
            Symbol::Packs => {
                // A picture in its frame (the sun and two hills in it), and the edges of
                // two more behind it, each lighter.
                let (x0, y0, x1, y1) = (0.14, 0.38, 0.66, 0.84);
                let edge = |a: [f32; 2], b: [f32; 2], o: f32| (Shape::Line(a, b, 0.07), o);
                let mut v = vec![
                    edge([x0, y0], [x1, y0], 1.0),
                    edge([x1, y0], [x1, y1], 1.0),
                    edge([x1, y1], [x0, y1], 1.0),
                    edge([x0, y1], [x0, y0], 1.0),
                    (Shape::Line([0.29, 0.52], [0.291, 0.52], 0.1), 1.0),
                    edge([0.22, 0.77], [0.36, 0.61], 1.0),
                    edge([0.36, 0.61], [0.46, 0.72], 1.0),
                    edge([0.43, 0.69], [0.51, 0.6], 1.0),
                    edge([0.51, 0.6], [0.59, 0.77], 1.0),
                ];
                for (d, o) in [(0.09, 0.6), (0.18, 0.35)] {
                    v.push(edge([x0 + d, y0 - d], [x1 + d, y0 - d], o));
                    v.push(edge([x1 + d, y0 - d], [x1 + d, y1 - d], o));
                }
                v
            }
            Symbol::ContainerPreview => {
                // The lid; under it three slots by two, faint, the first one full.
                let mut v = vec![bar(0.12, 0.12, 0.88, 0.3, leaf(0.07))];
                for (row, y) in [0.38, 0.63].into_iter().enumerate() {
                    for (column, x) in [0.12, 0.395, 0.67].into_iter().enumerate() {
                        let full = row == 0 && column == 0;
                        let slot = Shape::Bar([x, y, x + 0.21, y + 0.21], leaf(0.05));
                        v.push((slot, if full { 1.0 } else { 0.4 }));
                    }
                }
                v
            }
            Symbol::Display => vec![
                bar(0.125, 0.2, 0.875, 0.7, leaf(0.125)),
                (Shape::Bar([0.375, 0.75, 0.625, 0.85], leaf(0.05)), 0.6),
            ],
            Symbol::Sound => vec![
                // The speaker and three waves, each taller and lighter than the last.
                bar(0.12, 0.36, 0.32, 0.64, leaf(0.075)),
                bar(0.38, 0.24, 0.52, 0.76, leaf(0.05)),
                (Shape::Bar([0.58, 0.14, 0.72, 0.86], leaf(0.05)), 0.7),
                (Shape::Bar([0.78, 0.32, 0.9, 0.68], leaf(0.05)), 0.45),
            ],
            Symbol::Person => vec![
                bar(0.4, 0.1, 0.6, 0.3, leaf(0.1)),
                bar(0.15, 0.35, 0.85, 0.5, leaf(0.075)),
                bar(0.4, 0.5, 0.6, 0.7, leaf(0.05)),
                (Shape::Bar([0.3, 0.7, 0.45, 0.92], leaf(0.07)), 0.55),
                (Shape::Bar([0.55, 0.7, 0.7, 0.92], leaf(0.07)), 0.55),
            ],
            Symbol::Skin => vec![
                bar(0.325, 0.1, 0.675, 0.4, leaf(0.1)),
                bar(0.25, 0.45, 0.75, 0.75, leaf(0.075)),
                (Shape::Bar([0.1, 0.45, 0.22, 0.75], leaf(0.05)), 0.6),
                (Shape::Bar([0.78, 0.45, 0.9, 0.75], leaf(0.05)), 0.6),
                (Shape::Bar([0.3, 0.78, 0.47, 0.93], leaf(0.05)), 0.5),
                (Shape::Bar([0.53, 0.78, 0.7, 0.93], leaf(0.05)), 0.5),
            ],
            Symbol::Language => vec![
                bar(0.12, 0.17, 0.57, 0.55, leaf(0.125)),
                (Shape::Bar([0.43, 0.45, 0.88, 0.83], leaf(0.125)), 0.6),
            ],
            Symbol::Globe => vec![
                (Shape::Ring([0.5, 0.5], 0.3, 0.1), 1.0),
                (Shape::Line([0.5, 0.24], [0.5, 0.76], 0.08), 0.55),
                (Shape::Line([0.24, 0.5], [0.76, 0.5], 0.08), 0.55),
            ],
        }
    }

    /// The symbol's colour and coverage at `p` of its cell, a cell being `size` texels
    /// wide: RGBA8, premultiplied.
    fn texel(pieces: &[Piece], p: [f32; 2], size: f32) -> [u8; 4] {
        // Upright again: the top of the cell leans to the right.
        let upright = [p[0] + SLANT * (p[1] - 0.5), p[1]];
        let mut alpha = 0.0f32;
        for &(shape, opacity) in pieces {
            let covered = (0.5 - shape.distance(upright) * size).clamp(0.0, 1.0);
            alpha = alpha.max(opacity * covered);
        }
        let t = (p[0] + p[1] - 0.45).clamp(0.0, 1.0);
        let mut out = [0, 0, 0, (alpha * 255.0).round() as u8];
        for c in 0..3 {
            let v = CRIMSON[c] + (ORANGE[c] - CRIMSON[c]) * t;
            out[c] = (v * alpha).round() as u8;
        }
        out
    }
}

/// Every symbol in one texture.
#[derive(Debug, Clone)]
pub struct SymbolSheet {
    /// Side of level 0.
    pub size: u32,
    /// RGBA8, premultiplied, level 0 first, each half the one before.
    pub levels: Vec<Vec<u8>>,
}

impl SymbolSheet {
    /// Draws them.
    pub fn new() -> SymbolSheet {
        let pieces: Vec<Vec<Piece>> = Symbol::ALL.iter().map(|s| s.pieces()).collect();
        let levels = (0..LEVELS)
            .map(|level| {
                let cell = CELL >> level;
                let side = (GRID * cell) as usize;
                let mut pixels = vec![0u8; side * side * 4];
                for (i, out) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = ((i % side) as u32, (i / side) as u32);
                    let symbol = ((y / cell) * GRID + x / cell) as usize;
                    let Some(pieces) = pieces.get(symbol) else {
                        continue;
                    };
                    let p = [
                        ((x % cell) as f32 + 0.5) / cell as f32,
                        ((y % cell) as f32 + 0.5) / cell as f32,
                    ];
                    *out = Symbol::texel(pieces, p, cell as f32);
                }
                pixels
            })
            .collect();
        SymbolSheet {
            size: GRID * CELL,
            levels,
        }
    }
}

impl Default for SymbolSheet {
    fn default() -> SymbolSheet {
        SymbolSheet::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texels of `symbol`'s cell in level 0.
    fn cell(sheet: &SymbolSheet, symbol: Symbol) -> Vec<[u8; 4]> {
        let side = sheet.size as usize;
        let i = symbol as usize;
        let (col, row) = (i % GRID as usize, i / GRID as usize);
        let c = CELL as usize;
        let texels = sheet.levels[0].as_chunks::<4>().0;
        (0..c * c)
            .map(|k| texels[(row * c + k / c) * side + col * c + k % c])
            .collect()
    }

    #[test]
    fn every_symbol_is_drawn_in_its_cell_at_every_level() {
        let sheet = SymbolSheet::new();
        assert_eq!(sheet.levels.len(), LEVELS as usize);
        for (l, level) in sheet.levels.iter().enumerate() {
            let side = (sheet.size >> l) as usize;
            assert_eq!(level.len(), side * side * 4);
            // Premultiplied: no channel exceeds alpha (but by rounding).
            let texels = level.as_chunks::<4>().0;
            assert!(texels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
        }
        assert_eq!(sheet.size >> (LEVELS - 1), GRID * 4);
        let c = CELL as usize;
        let mut filled = Vec::new();
        assert!(Symbol::ALL.len() <= (GRID * GRID) as usize);
        for &symbol in Symbol::ALL {
            let texels = cell(&sheet, symbol);
            // Its edge is clear (nothing runs into the next cell), and a good part of
            // it is solid, none of it more than half the cell.
            let edge = |k: usize| [k % c, k / c].iter().any(|v| *v == 0 || *v == c - 1);
            assert!(
                (0..c * c).filter(|k| edge(*k)).all(|k| texels[k][3] == 0),
                "{symbol:?}"
            );
            let solid = texels.iter().filter(|p| p[3] == 255).count() as f32 / (c * c) as f32;
            assert!((0.1..0.5).contains(&solid), "{symbol:?}: {solid}");
            filled.push(texels.iter().map(|p| p[3]).collect::<Vec<u8>>());
            let uv = symbol.uv();
            let side = 1.0 / GRID as f32;
            assert!(
                (uv[2] - uv[0] - side).abs() < 1e-6 && (uv[3] - uv[1] - side).abs() < 1e-6,
                "{uv:?}"
            );
        }
        // No two are alike, and no two stand in the same cell.
        for a in 0..filled.len() {
            for b in 0..a {
                assert_ne!(filled[a], filled[b]);
                assert_ne!(Symbol::ALL[a].uv(), Symbol::ALL[b].uv());
            }
        }
    }

    #[test]
    fn the_pieces_lean_and_run_from_crimson_to_orange() {
        let sheet = SymbolSheet::new();
        let c = CELL as usize;
        // The tall bar of the signal: its left edge is further right at its top.
        let texels = cell(&sheet, Symbol::Signal);
        // (It stands right of 0.6 at both rows, 0.3 and 0.7 down; the bar before it ends
        // left of that.)
        let left = |y: usize| {
            (c * 6 / 10..c)
                .find(|&x| texels[y * c + x][3] == 255)
                .unwrap()
        };
        let (top, bottom) = (left(c * 3 / 10), left(c * 7 / 10));
        assert!(top > bottom, "{top} {bottom}");
        assert!(
            (top - bottom).abs_diff((SLANT * 0.4 * c as f32).round() as usize) <= 1,
            "{top} {bottom}"
        );
        // Redder at the upper left than at the lower right.
        let solid: Vec<(usize, [u8; 4])> = texels
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, p)| p[3] == 255)
            .collect();
        let (first, last) = (solid[0].1, solid[solid.len() - 1].1);
        assert!(
            first[1] < last[1] && first[0] <= last[0],
            "{first:?} {last:?}"
        );
        // A corner of a key that is round, and one that is sharp.
        let keys = cell(&sheet, Symbol::Keys);
        let at = |x: f32, y: f32| keys[(y * c as f32) as usize * c + (x * c as f32) as usize][3];
        // (The middle key of the lower row: 0.375 to 0.625 by 0.525 to 0.775, leaning.)
        let lean = |x: f32, y: f32| x - SLANT * (y - 0.5);
        assert_eq!(
            at(lean(0.387, 0.537), 0.537),
            0,
            "its upper left is cut round"
        );
        assert_eq!(at(lean(0.613, 0.537), 0.537), 255, "its upper right is not");
    }
}
