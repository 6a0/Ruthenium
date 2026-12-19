//! The built scenes of the dedicated-server benchmark (`cargo xtask bench dedicated --scene`):
//! what a route's world holds beyond the terrain. A bare route (idle, spin, walk, fly)
//! measures the terrain; these measure what stands on it.
//!
//! Two are made up to find costs, each of one kind of thing and far more of it than a
//! server shows:
//! - `blocks`: a field of some 1,500 block entities within their drawing distance:
//!   chests, shulker boxes, banners, heads, signs with text, bells, pots.
//! - `crowd`: 400 players (mannequins) in armour with trims and glint, holding items,
//!   each with a name on a team and a hologram riding on its head; half of them walk.
//! - `glow1`, `glow10`, `glow100`, `glow400`: the crowd with that many of its players
//!   glowing, each in its team's colour, and nothing else changed: the outline's cost
//!   is a scene's frame less the crowd's, and what of it grows with the number.
//!
//! Two are meant to be what a player meets:
//! - `lobby`: a server's hub on a platform in the sky: sixty players standing and
//!   walking, characters with holograms, leaderboards, join signs, portals, a fountain,
//!   trees, heads, banners, armour stands, item frames, particles every tick, a
//!   sidebar, a boss bar and chat; the player stands in it in survival mode and turns.
//! - `base`: a survival base at the spawn: a storage wall of chests with item frames,
//!   furnaces, an enchanting corner, fields, pens of animals, a row of villagers, pets,
//!   dropped items, torches, other players; the player stands in it in armour with a
//!   full hotbar and turns.
//!
//! A scene is a route (a motion of [`crate::routes`], a place to stand) and two functions
//! of a data pack written into the trial's world: `bench:setup`, which the controller
//! runs once the player is there and the scene's chunks are loaded, and `bench:tick`,
//! which the server runs every tick. Both clients meet the same server, so the scene is
//! the same for both; what moves by itself (animals, particles) is not the same frame
//! for frame, and the two pictures are compared by eye.
//!
//! Everything is placed relative to the world's spawn, with a generator of its own
//! for what varies, so a scene is the same commands every time.

/// The scenes this module builds, in the order reports list them.
pub const NAMES: &[&str] = &[
    "blocks", "crowd", "glow1", "glow10", "glow100", "glow400", "lobby", "base",
];

#[derive(Debug, Clone)]
pub struct Scene {
    pub name: &'static str,
    /// The route's motion: a scene of [`crate::routes::SCENES`].
    pub motion: &'static str,
    /// Where the player's feet are, and where it looks.
    pub start: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    /// Hovering there in creative flight; otherwise standing there in survival mode.
    pub hover: bool,
    /// `bench:setup`'s commands.
    pub setup: Vec<String>,
    /// `bench:tick`'s commands.
    pub tick: Vec<String>,
    /// Blocks of the scene that must be loaded before the setup can run.
    pub probes: Vec<[i32; 3]>,
}

/// The scene called `name` in a world whose spawn block is `spawn`.
pub fn scene(name: &str, spawn: [f64; 3]) -> Option<Scene> {
    let spawn = [spawn[0] as i32, spawn[1] as i32, spawn[2] as i32];
    match name {
        "blocks" => Some(blocks(spawn)),
        "crowd" => Some(crowd(spawn, "crowd", 0)),
        "glow1" => Some(crowd(spawn, "glow1", 1)),
        "glow10" => Some(crowd(spawn, "glow10", 10)),
        "glow100" => Some(crowd(spawn, "glow100", 100)),
        "glow400" => Some(crowd(spawn, "glow400", 400)),
        "lobby" => Some(lobby(spawn)),
        "base" => Some(base(spawn)),
        _ => None,
    }
}

/// Commands relative to an origin, and the generator of what varies.
struct Build {
    origin: [i32; 3],
    commands: Vec<String>,
    seed: u64,
}

impl Build {
    fn new(origin: [i32; 3], seed: u64) -> Build {
        Build {
            origin,
            commands: Vec::new(),
            seed,
        }
    }

    /// The next number below `n` (a 64-bit LCG's high bits).
    fn pick(&mut self, n: u32) -> u32 {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.seed >> 33) % u64::from(n.max(1))) as u32
    }

    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.pick(list.len() as u32) as usize]
    }

    fn block(&self, p: [i32; 3]) -> [i32; 3] {
        [
            self.origin[0] + p[0],
            self.origin[1] + p[1],
            self.origin[2] + p[2],
        ]
    }

    fn at(&self, p: [i32; 3]) -> String {
        let [x, y, z] = self.block(p);
        format!("{x} {y} {z}")
    }

    /// A place in the scene: `p` is from the origin block's north-west bottom corner.
    fn point(&self, p: [f64; 3]) -> String {
        format!(
            "{:?} {:?} {:?}",
            f64::from(self.origin[0]) + p[0],
            f64::from(self.origin[1]) + p[1],
            f64::from(self.origin[2]) + p[2]
        )
    }

    fn raw(&mut self, command: impl Into<String>) {
        self.commands.push(command.into());
    }

    fn set(&mut self, p: [i32; 3], block: &str) {
        let at = self.at(p);
        self.raw(format!("setblock {at} {block}"));
    }

    fn fill(&mut self, a: [i32; 3], b: [i32; 3], block: &str) {
        let (a, b) = (self.at(a), self.at(b));
        self.raw(format!("fill {a} {b} {block}"));
    }

    fn summon(&mut self, kind: &str, p: [f64; 3], data: &str) {
        let at = self.point(p);
        self.raw(format!("summon minecraft:{kind} {at} {{{data}}}"));
    }
}

const COLOURS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];
const WOODS: [&str; 8] = [
    "oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "cherry", "bamboo",
];
const PATTERNS: [&str; 8] = [
    "stripe_center",
    "border",
    "creeper",
    "triangles_bottom",
    "cross",
    "gradient",
    "rhombus",
    "flower",
];
const SKULLS: [&str; 7] = [
    "skeleton_skull",
    "wither_skeleton_skull",
    "player_head",
    "zombie_head",
    "creeper_head",
    "piglin_head",
    "dragon_head",
];
const WORDS: [&str; 16] = [
    "Diamonds", "Storage", "Spawn", "Welcome", "Shop", "Buy 64", "Sell 32", "Iron", "Redstone",
    "Farm", "Do not", "Enter", "Arena", "Parkour", "Votes", "Rules",
];
const TRIMS: [(&str, &str); 6] = [
    ("gold", "bolt"),
    ("redstone", "sentry"),
    ("emerald", "coast"),
    ("amethyst", "wild"),
    ("diamond", "ward"),
    ("quartz", "spire"),
];
const HELD: [&str; 10] = [
    "diamond_sword",
    "netherite_sword",
    "bow",
    "iron_pickaxe",
    "diamond_axe",
    "trident",
    "crossbow",
    "golden_apple",
    "oak_stairs",
    "torch",
];

/// A sign's text: four lines from the words, in this colour, glowing or not.
fn sign_text(b: &mut Build) -> String {
    let lines: Vec<String> = (0..4)
        .map(|_| format!("{{text:\"{} {}\"}}", b.of(&WORDS), b.pick(100)))
        .collect();
    let glowing = b.pick(3) == 0;
    let colour = if glowing { b.of(&COLOURS) } else { "black" };
    format!(
        "{{front_text:{{messages:[{}],color:\"{colour}\",has_glowing_text:{}b}},is_waxed:1b}}",
        lines.join(","),
        u8::from(glowing)
    )
}

fn banner_patterns(b: &mut Build) -> String {
    let (first, second) = (b.of(&PATTERNS), b.of(&PATTERNS));
    let (c1, c2) = (b.of(&COLOURS), b.of(&COLOURS));
    format!(
        "{{patterns:[{{pattern:\"minecraft:{first}\",color:\"{c1}\"}},{{pattern:\"minecraft:{second}\",color:\"{c2}\"}}]}}"
    )
}

/// One of four sets of armour, by `kind`: iron, trimmed diamond, enchanted netherite,
/// dyed leather; then what the hands hold.
fn equipment(b: &mut Build, kind: u32, hands: bool) -> String {
    let piece = |material: &str, part: &str, components: &str| {
        if components.is_empty() {
            format!("{{id:\"minecraft:{material}_{part}\"}}")
        } else {
            format!("{{id:\"minecraft:{material}_{part}\",components:{{{components}}}}}")
        }
    };
    let (material, components) = match kind % 4 {
        0 => ("iron", String::new()),
        1 => {
            let (trim, pattern) = TRIMS[b.pick(TRIMS.len() as u32) as usize];
            (
                "diamond",
                format!(
                    "\"minecraft:trim\":{{material:\"minecraft:{trim}\",pattern:\"minecraft:{pattern}\"}}"
                ),
            )
        }
        2 => (
            "netherite",
            "\"minecraft:enchantments\":{\"minecraft:protection\":4}".to_owned(),
        ),
        _ => (
            "leather",
            format!("\"minecraft:dyed_color\":{}", b.pick(0x100_0000)),
        ),
    };
    let mut slots = vec![
        format!("head:{}", piece(material, "helmet", &components)),
        format!("chest:{}", piece(material, "chestplate", &components)),
        format!("legs:{}", piece(material, "leggings", &components)),
        format!("feet:{}", piece(material, "boots", &components)),
    ];
    if hands {
        slots.push(format!("mainhand:{{id:\"minecraft:{}\"}}", b.of(&HELD)));
        if b.pick(3) == 0 {
            slots.push("offhand:{id:\"minecraft:shield\"}".to_owned());
        }
    }
    format!("equipment:{{{}}}", slots.join(","))
}

/// The teams the figures are on: a colour and a prefix each, as a server's ranks are.
fn teams(b: &mut Build) {
    for (team, colour, prefix) in [
        ("owner", "red", "[OWNER] "),
        ("vip", "gold", "[VIP] "),
        ("mvp", "aqua", "[MVP+] "),
        ("member", "gray", ""),
    ] {
        b.raw(format!("team add {team}"));
        b.raw(format!("team modify {team} color {colour}"));
        b.raw(format!("team modify {team} collisionRule never"));
        if !prefix.is_empty() {
            b.raw(format!(
                "team modify {team} prefix {{text:\"{prefix}\",color:\"{colour}\",bold:true}}"
            ));
        }
        b.raw(format!(
            "team join {team} @e[type=minecraft:mannequin,tag={team}]"
        ));
    }
}

const RANKS: [&str; 4] = ["member", "member", "vip", "mvp"];

/// A player: a mannequin with a profile of its own (so the default skin by its id, and
/// no look-up), a name, a rank's tag, and what it wears, holds and carries on its head.
fn figure(b: &mut Build, n: u32, p: [f64; 3], yaw: f32, tags: &[&str], hologram: bool) {
    let rank = if n == 0 {
        "owner"
    } else {
        RANKS[b.pick(4) as usize]
    };
    let mut data = vec![
        format!("Rotation:[{yaw}f,0f]"),
        format!("profile:{{name:\"Player{n}\",id:[I;0,0,0,{}]}}", n + 1),
        format!("CustomName:{{text:\"Player{n}\"}}"),
        "CustomNameVisible:1b".to_owned(),
        "hide_description:true".to_owned(),
        "immovable:true".to_owned(),
        "NoGravity:true".to_owned(),
    ];
    let mut all = vec![rank.to_owned()];
    all.extend(tags.iter().map(|t| (*t).to_owned()));
    data.push(format!(
        "Tags:[{}]",
        all.iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(",")
    ));
    // Three in four wear armour; half of those hold something.
    let kind = b.pick(16);
    if kind < 12 {
        let hands = b.pick(2) == 0;
        data.push(equipment(b, kind, hands));
    }
    if hologram {
        let level = b.pick(200);
        let colour = b.of(&["gold", "aqua", "green", "light_purple"]);
        data.push(format!(
            "Passengers:[{{id:\"minecraft:text_display\",billboard:\"center\",shadow:1b,transformation:{{translation:[0f,0.55f,0f],scale:[1f,1f,1f],left_rotation:[0f,0f,0f,1f],right_rotation:[0f,0f,0f,1f]}},text:[{{text:\"Level {level}\\n\",color:\"{colour}\"}},{{text:\"{} wins  {} kills\",color:\"white\"}}]}}]",
            b.pick(500),
            b.pick(5000)
        ));
    }
    b.summon("mannequin", p, &data.join(","));
}

/// A field of block entities under a camera hovering at its north edge: 25 rows of 53,
/// every row of one kind, all within the 64 blocks block entities are drawn to.
fn blocks(spawn: [i32; 3]) -> Scene {
    let mut b = Build::new([spawn[0], spawn[1] + 49, spawn[2]], 0xB10C);
    b.fill([-27, -1, 0], [27, -1, 51], "minecraft:smooth_stone");
    for row in 0..25 {
        let z = 2 + row * 2;
        for x in -26..=26 {
            let n = (x + 26) as usize;
            match row % 13 {
                0 => b.set([x, 0, z], "chest[facing=north,type=single]"),
                1 => {
                    let side = if n.is_multiple_of(2) { "right" } else { "left" };
                    b.set([x, 0, z], &format!("chest[facing=north,type={side}]"));
                }
                2 => {
                    let kind = ["ender_chest", "trapped_chest", "copper_chest"][n % 3];
                    let single = if kind == "ender_chest" { "" } else { ",type=single" };
                    b.set([x, 0, z], &format!("{kind}[facing=north{single}]"));
                }
                3 => b.set([x, 0, z], &format!("{}_shulker_box[facing=up]", COLOURS[n % 16])),
                4 | 9 => {
                    let patterns = banner_patterns(&mut b);
                    let rotation = b.pick(16);
                    b.set(
                        [x, 0, z],
                        &format!("{}_banner[rotation={rotation}]{patterns}", COLOURS[n % 16]),
                    );
                }
                5 => {
                    let rotation = 6 + b.pick(5);
                    b.set([x, 0, z], &format!("{}[rotation={rotation}]", SKULLS[n % 7]));
                }
                6 | 11 => {
                    let text = sign_text(&mut b);
                    b.set([x, 0, z], &format!("{}_sign[rotation=8]{text}", WOODS[n % 8]));
                }
                7 => {
                    // Hanging from a bar of blocks above them.
                    b.set([x, 2, z], "minecraft:smooth_stone");
                    let text = sign_text(&mut b);
                    b.set(
                        [x, 1, z],
                        &format!("{}_hanging_sign[rotation=8,attached=false]{text}", WOODS[n % 8]),
                    );
                }
                8 => {
                    let rotation = 6 + b.pick(5);
                    b.set(
                        [x, 0, z],
                        &format!(
                            "player_head[rotation={rotation}]{{profile:{{name:\"H{n}\",id:[I;0,0,0,{}]}}}}",
                            n + 1
                        ),
                    );
                }
                10 => {
                    // On the north face of a wall.
                    b.set([x, 0, z], "minecraft:stone_bricks");
                    b.set([x, 1, z], "minecraft:stone_bricks");
                    let text = sign_text(&mut b);
                    b.set(
                        [x, 0, z - 1],
                        &format!("{}_wall_sign[facing=north]{text}", WOODS[n % 8]),
                    );
                    let patterns = banner_patterns(&mut b);
                    b.set(
                        [x, 1, z - 1],
                        &format!("{}_wall_banner[facing=north]{patterns}", COLOURS[n % 16]),
                    );
                }
                _ => match n % 4 {
                    0 => b.set([x, 0, z], "bell[attachment=floor,facing=north]"),
                    1 => b.set(
                        [x, 0, z],
                        "decorated_pot{sherds:[\"minecraft:angler_pottery_sherd\",\"minecraft:brick\",\"minecraft:arms_up_pottery_sherd\",\"minecraft:brick\"]}",
                    ),
                    2 => b.set([x, 0, z], "enchanting_table"),
                    _ => b.set([x, 0, z], "conduit[waterlogged=false]"),
                },
            }
        }
    }
    let origin = b.origin;
    Scene {
        name: "blocks",
        motion: "idle",
        start: [
            f64::from(origin[0]) + 0.5,
            f64::from(origin[1]) + 14.0,
            f64::from(origin[2]) - 3.5,
        ],
        yaw: 0.0,
        pitch: 32.0,
        hover: true,
        probes: vec![b.block([-27, -1, 0]), b.block([27, -1, 51])],
        setup: b.commands,
        tick: Vec::new(),
    }
}

/// The crowd's players in the order they come to glow: the first stands in its middle,
/// and every further one a step that is no divisor's multiple on, so that any number of
/// them is spread over the rows and the columns, the walking and the standing, and a
/// larger number glows where a smaller one did.
fn glow_order() -> impl Iterator<Item = u32> {
    (0..CROWD).map(|k| (190 + k * 157) % CROWD)
}

const CROWD: u32 = 400;

/// 400 players twenty abreast under a camera hovering before them; every second one
/// walks a small circle. The first `glowing` of [`glow_order`] glow.
fn crowd(spawn: [i32; 3], name: &'static str, glowing: u32) -> Scene {
    let mut b = Build::new([spawn[0], spawn[1] + 49, spawn[2]], 0xC0DE);
    b.fill([-18, -1, 0], [18, -1, 36], "minecraft:polished_andesite");
    let mut glows = [false; CROWD as usize];
    for n in glow_order().take(glowing as usize) {
        glows[n as usize] = true;
    }
    for n in 0..CROWD {
        let (row, column) = (n / 20, n % 20);
        let p = [
            f64::from(column) * 1.7 - 15.65,
            0.0,
            2.5 + f64::from(row) * 1.7,
        ];
        let walks = (row + column) % 2 == 0;
        let tags: &[&str] = match (walks, glows[n as usize]) {
            (true, true) => &["walk", "glow"],
            (true, false) => &["walk"],
            (false, true) => &["glow"],
            (false, false) => &[],
        };
        figure(&mut b, n, p, 180.0, tags, true);
    }
    teams(&mut b);
    if glowing > 0 {
        // After the teams: the outline's colour is the team's.
        b.raw(
            "execute as @e[type=minecraft:mannequin,tag=glow] run data merge entity @s {Glowing:1b}",
        );
    }
    let origin = b.origin;
    Scene {
        name,
        motion: "idle",
        start: [
            f64::from(origin[0]) + 0.5,
            f64::from(origin[1]) + 11.0,
            f64::from(origin[2]) - 4.5,
        ],
        yaw: 0.0,
        pitch: 28.0,
        hover: true,
        probes: vec![b.block([-18, -1, 0]), b.block([18, -1, 36])],
        setup: b.commands,
        // A circle 0.7 blocks in radius, a turn in four seconds.
        tick: vec![
            "execute as @e[type=minecraft:mannequin,tag=walk] at @s run tp @s ^ ^ ^0.055 ~4.5 ~"
                .to_owned(),
        ],
    }
}

/// A tree: a trunk and a rounded crown.
fn tree(b: &mut Build, x: i32, z: i32, wood: &str) {
    b.fill(
        [x - 2, 4, z - 2],
        [x + 2, 5, z + 2],
        &format!("{wood}_leaves[persistent=true]"),
    );
    b.fill(
        [x - 1, 6, z - 1],
        [x + 1, 7, z + 1],
        &format!("{wood}_leaves[persistent=true]"),
    );
    b.fill([x, 0, z], [x, 5, z], &format!("{wood}_log"));
}

/// A server's hub, 61 blocks square, 79 blocks above the spawn.
fn lobby(spawn: [i32; 3]) -> Scene {
    let mut b = Build::new([spawn[0], spawn[1] + 79, spawn[2]], 0x10BB);
    // The floor: quartz with rings and paths, a rim, and a slab of stone under it.
    b.fill([-30, -2, -30], [30, -2, 30], "minecraft:stone");
    b.fill([-30, -1, -30], [30, -1, 30], "minecraft:smooth_quartz");
    for r in [29, 21, 13] {
        b.fill([-r, -1, -r], [r, -1, -r], "minecraft:polished_blackstone");
        b.fill([-r, -1, r], [r, -1, r], "minecraft:polished_blackstone");
        b.fill([-r, -1, -r], [-r, -1, r], "minecraft:polished_blackstone");
        b.fill([r, -1, -r], [r, -1, r], "minecraft:polished_blackstone");
    }
    b.fill([-1, -1, -30], [1, -1, 30], "minecraft:light_blue_concrete");
    b.fill([-30, -1, -1], [30, -1, 1], "minecraft:light_blue_concrete");
    b.fill([-30, 0, -30], [30, 0, -30], "minecraft:stone_brick_wall");
    b.fill([-30, 0, 30], [30, 0, 30], "minecraft:stone_brick_wall");
    b.fill([-30, 0, -30], [-30, 0, 30], "minecraft:stone_brick_wall");
    b.fill([30, 0, -30], [30, 0, 30], "minecraft:stone_brick_wall");
    // Glass at the corners, three high.
    for (sx, sz) in [(-1i32, -1i32), (-1, 1), (1, -1), (1, 1)] {
        let glass = COLOURS[(3 + sx + 2 * sz).rem_euclid(16) as usize];
        b.fill(
            [sx * 29, 0, sz * 22],
            [sx * 29, 2, sz * 29],
            &format!("minecraft:{glass}_stained_glass"),
        );
        b.fill(
            [sx * 22, 0, sz * 29],
            [sx * 29, 2, sz * 29],
            &format!("minecraft:{glass}_stained_glass"),
        );
    }
    // The fountain in the middle: a basin of water around a pillar of light.
    b.fill([-4, 0, -4], [4, 0, 4], "minecraft:stone_bricks");
    b.fill([-3, 0, -3], [3, 0, 3], "minecraft:water");
    b.fill([0, 0, 0], [0, 4, 0], "minecraft:quartz_pillar");
    b.set([0, 5, 0], "minecraft:sea_lantern");
    b.fill([-1, 4, 0], [1, 4, 0], "minecraft:water");
    // Trees in a ring, lanterns on posts between them.
    for (n, (x, z)) in [
        (-24, -24),
        (-24, -8),
        (-24, 8),
        (-24, 24),
        (24, -24),
        (24, -8),
        (24, 8),
        (24, 24),
        (-8, -24),
        (8, -24),
        (-8, 24),
        (8, 24),
    ]
    .into_iter()
    .enumerate()
    {
        tree(&mut b, x, z, ["oak", "birch", "cherry"][n % 3]);
    }
    for n in 0..16 {
        let (x, z) = match n / 4 {
            0 => (-17 + (n % 4) * 11, -17),
            1 => (-17 + (n % 4) * 11, 17),
            2 => (-17, -11 + (n % 4) * 8),
            _ => (17, -11 + (n % 4) * 8),
        };
        b.fill([x, 0, z], [x, 1, z], "minecraft:oak_fence");
        b.set([x, 2, z], "minecraft:lantern[hanging=false]");
    }
    // Four games, one on each side: a portal in its frame, a character before it with
    // a hologram, join signs and banners beside it.
    let games = ["BedWars", "SkyBlock", "Survival", "Duels"];
    for (side, game) in games.iter().enumerate() {
        // Along the wall (u) and out from the middle (v).
        let place = |u: i32, v: i32| match side {
            0 => [u, 0, -v],
            1 => [v, 0, u],
            2 => [-u, 0, v],
            _ => [-v, 0, -u],
        };
        let lift = |p: [i32; 3], y: i32| [p[0], p[1] + y, p[2]];
        let (axis, facing, away) = match side {
            0 => ("x", "south", 0.0),
            1 => ("z", "west", 90.0),
            2 => ("x", "north", 180.0),
            _ => ("z", "east", 270.0),
        };
        for u in -3..=3i32 {
            for y in 0..6 {
                let frame = u.abs() == 3 || y == 0 || y == 5;
                let block = if frame {
                    "minecraft:obsidian".to_owned()
                } else {
                    format!("minecraft:nether_portal[axis={axis}]")
                };
                b.set(lift(place(u, 27), y), &block);
            }
        }
        for (n, u) in [-6, -5, 5, 6].into_iter().enumerate() {
            for y in 0..3 {
                b.set(lift(place(u, 27), y), "minecraft:stone_bricks");
            }
            for y in 0..2 {
                let text = sign_text(&mut b);
                b.set(
                    lift(place(u, 26), y),
                    &format!("{}_wall_sign[facing={facing}]{text}", WOODS[(side + n) % 8]),
                );
            }
            let patterns = banner_patterns(&mut b);
            b.set(
                lift(place(u, 26), 2),
                &format!(
                    "{}_wall_banner[facing={facing}]{patterns}",
                    COLOURS[(side * 4 + n) % 16]
                ),
            );
        }
        let at = place(0, 23);
        let p = [f64::from(at[0]) + 0.5, 0.0, f64::from(at[2]) + 0.5];
        let worn = equipment(&mut b, side as u32, true);
        b.summon(
            "mannequin",
            p,
            &format!(
                "Rotation:[{away}f,0f],profile:{{name:\"{game}\",id:[I;0,0,1,{}]}},hide_description:true,immovable:true,NoGravity:true,Tags:[\"member\"],{worn}",
                side + 1
            ),
        );
        let playing = 20 + b.pick(400);
        b.summon(
            "text_display",
            [p[0], 2.6, p[2]],
            &format!(
                "billboard:\"center\",shadow:1b,text:[{{text:\"{game}\\n\",color:\"gold\",bold:true}},{{text:\"CLICK TO PLAY\\n\",color:\"green\"}},{{text:\"{playing} playing\",color:\"gray\"}}]"
            ),
        );
        b.summon(
            "item_display",
            [p[0], 3.9, p[2]],
            &format!(
                "billboard:\"vertical\",item:{{id:\"minecraft:{}\"}}",
                ["red_bed", "grass_block", "diamond_pickaxe", "iron_sword"][side]
            ),
        );
    }
    // Leaderboards: fifteen lines each, standing between the games.
    for (n, (x, z, yaw)) in [
        (-12.5, -12.5, 45.0),
        (13.5, -12.5, 315.0),
        (-12.5, 13.5, 135.0),
        (13.5, 13.5, 225.0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut lines = vec![format!(
            "{{text:\"TOP {}\\n\",color:\"gold\",bold:true}}",
            ["WINS", "KILLS", "VOTES", "PLAYTIME"][n]
        )];
        for place in 1..=14 {
            let (who, score) = (b.pick(400), 9000 - place * 317 - b.pick(200));
            lines.push(format!(
                "{{text:\"{place}. Player{who}  {score}\\n\",color:\"{}\"}}",
                if place <= 3 { "yellow" } else { "white" }
            ));
        }
        b.summon(
            "text_display",
            [x, 2.2, z],
            &format!(
                "Rotation:[{yaw}f,0f],billboard:\"fixed\",line_width:260,text:[{}]",
                lines.join(",")
            ),
        );
    }
    // Heads on posts along the paths, armour on stands, items in frames, crates.
    for n in 0..24 {
        let (x, z) = match n / 6 {
            0 => (-3, -8 - (n % 6) * 3),
            1 => (3, 8 + (n % 6) * 3),
            2 => (-8 - (n % 6) * 3, 3),
            _ => (8 + (n % 6) * 3, -3),
        };
        b.set([x, 0, z], "minecraft:stone_brick_wall");
        let rotation = b.pick(16);
        b.set(
            [x, 1, z],
            &format!(
                "player_head[rotation={rotation}]{{profile:{{name:\"Top{n}\",id:[I;0,0,2,{}]}}}}",
                n + 1
            ),
        );
    }
    for n in 0..12u32 {
        let (x, z) = match n / 3 {
            0 => (-10.5 + f64::from(n % 3) * 2.0, -19.5),
            1 => (6.5 + f64::from(n % 3) * 2.0, 20.5),
            2 => (-19.5, 6.5 + f64::from(n % 3) * 2.0),
            _ => (20.5, -10.5 + f64::from(n % 3) * 2.0),
        };
        let worn = equipment(&mut b, n, true);
        b.summon(
            "armor_stand",
            [x, 0.0, z],
            &format!("Rotation:[{}f,0f],ShowArms:1b,NoGravity:1b,{worn}", n * 30),
        );
    }
    b.fill([10, 0, -21], [17, 2, -21], "minecraft:spruce_planks");
    for n in 0..16i32 {
        let (x, y) = (10 + n % 8, n / 8);
        b.summon(
            "item_frame",
            [f64::from(x) + 0.5, f64::from(y) + 0.5, -19.5],
            &format!(
                "Facing:3b,Fixed:1b,Invulnerable:1b,Item:{{id:\"minecraft:{}\",count:1}}",
                [
                    "diamond_sword",
                    "golden_apple",
                    "ender_pearl",
                    "elytra",
                    "totem_of_undying",
                    "nether_star",
                    "compass",
                    "clock"
                ][(n % 8) as usize]
            ),
        );
    }
    for n in 0..12 {
        let x = -17 + n;
        let block = match n % 4 {
            0 => "chest[facing=south,type=single]".to_owned(),
            1 => "ender_chest[facing=south]".to_owned(),
            2 => format!("{}_shulker_box[facing=up]", COLOURS[n as usize]),
            _ => "chest[facing=south,type=single]".to_owned(),
        };
        b.set([x, 0, -21], &block);
    }
    // Sixty players: thirty stand in groups, thirty walk rings around the fountain.
    for n in 0..60u32 {
        let walks = n % 2 == 0;
        if walks {
            let ring = 6.0 + f64::from(n % 5) * 2.3;
            let angle = f64::from(b.pick(360)).to_radians();
            let p = [0.5 + ring * angle.cos(), 0.0, 0.5 + ring * angle.sin()];
            // Facing along the ring, counter-clockwise from above.
            let yaw = (angle.to_degrees() as f32) % 360.0;
            let tag = format!("ring{}", n % 5);
            figure(&mut b, n, p, yaw, &["walk", &tag], n % 3 != 0);
        } else {
            let group = n / 2 % 6;
            let (gx, gz) = [
                (-10.0, 8.0),
                (9.0, 9.0),
                (10.0, -9.0),
                (-9.0, -10.0),
                (0.0, 16.0),
                (16.0, 0.0),
            ][group as usize];
            let p = [
                gx + f64::from(b.pick(50)) / 10.0,
                0.0,
                gz + f64::from(b.pick(50)) / 10.0,
            ];
            let yaw = b.pick(360) as f32;
            figure(&mut b, n, p, yaw, &[], n % 3 != 0);
        }
    }
    teams(&mut b);
    // What the screen shows: a sidebar, a boss bar, health under names, a hotbar.
    b.raw("scoreboard objectives add bench dummy");
    b.raw("scoreboard objectives add lobby dummy {text:\"RUTHENIUM\",color:\"gold\",bold:true}");
    b.raw("scoreboard objectives modify lobby numberformat blank");
    b.raw("scoreboard objectives setdisplay sidebar lobby");
    for (n, line) in [
        "",
        "Rank: VIP",
        "Coins: 12,480",
        "Level: 47",
        "",
        "Players: 127",
        "Lobby: #3",
        "",
        "play.example.net",
    ]
    .iter()
    .rev()
    .enumerate()
    {
        // (A holder's name has no spaces: the line is its display name.)
        b.raw(format!("scoreboard players set line{n} lobby {n}"));
        b.raw(format!(
            "scoreboard players display name line{n} lobby {{text:\"{line}\"}}"
        ));
    }
    b.raw("scoreboard objectives add hp dummy {text:\"HP\",color:\"red\"}");
    b.raw("scoreboard objectives setdisplay below_name hp");
    b.raw("scoreboard players set @e[type=minecraft:mannequin] hp 20");
    b.raw("bossbar add bench:bar {text:\"Double coins weekend\",color:\"light_purple\"}");
    b.raw("bossbar set bench:bar color purple");
    b.raw("bossbar set bench:bar players @a");
    for (slot, item) in [
        (0, "compass"),
        (1, "nether_star"),
        (2, "clock"),
        (4, "ender_chest"),
        (7, "emerald"),
        (8, "red_bed"),
    ] {
        b.raw(format!(
            "item replace entity {} hotbar.{slot} with minecraft:{item}",
            crate::game::player()
        ));
    }
    let origin = b.origin;
    let centre = b.point([0.5, 0.0, 0.5]);
    let mut tick = Vec::new();
    // The walkers: each ring turns at its own pace about the fountain.
    for ring in 0..5 {
        let radius = 6.0 + f64::from(ring) * 2.3;
        // 0.11 blocks a tick along the ring: a stroll.
        let turn = (0.11 / radius).to_degrees();
        tick.push(format!(
            "execute as @e[type=minecraft:mannequin,tag=ring{ring}] at @s run tp @s ^ ^ ^0.11 ~{turn:.3} ~"
        ));
    }
    // Particles as a hub's effects make them, and a line of chat every two seconds.
    tick.push(format!(
        "execute positioned {centre} run particle minecraft:end_rod ~ ~6 ~ 2 2 2 0.02 6 force"
    ));
    tick.push(format!(
        "execute positioned {centre} run particle minecraft:cherry_leaves ~ ~9 ~ 20 0 20 0 4 force"
    ));
    tick.push(format!(
        "execute positioned {centre} run particle minecraft:happy_villager ~ ~1 ~ 12 1 12 0 2 force"
    ));
    tick.push(
        "execute at @e[type=minecraft:mannequin,tag=owner] run particle minecraft:flame ~ ~2.2 ~ 0.3 0.1 0.3 0.005 3 force"
            .to_owned(),
    );
    tick.push("scoreboard players add #chat bench 1".to_owned());
    tick.push(
        "execute if score #chat bench matches 40.. run tellraw @a [{text:\"[VIP] \",color:\"gold\"},{text:\"Player7\",color:\"gold\"},{text:\": anyone for bedwars?\",color:\"white\"}]"
            .to_owned(),
    );
    tick.push(
        "execute if score #chat bench matches 40.. run scoreboard players set #chat bench 0"
            .to_owned(),
    );
    Scene {
        name: "lobby",
        motion: "spin",
        start: [
            f64::from(origin[0]) + 0.5,
            f64::from(origin[1]),
            f64::from(origin[2]) + 8.5,
        ],
        yaw: 0.0,
        pitch: 0.0,
        hover: false,
        probes: vec![b.block([-30, -1, -30]), b.block([30, -1, 30])],
        setup: b.commands,
        tick,
    }
}

/// A survival base on a clearing 49 blocks square around the spawn.
fn base(spawn: [i32; 3]) -> Scene {
    let mut b = Build::new(spawn, 0xBA5E);
    // The clearing: grass on dirt, nothing above it.
    b.fill([-24, -4, -24], [24, -2, 24], "minecraft:dirt");
    b.fill([-24, -1, -24], [24, -1, 24], "minecraft:grass_block");
    b.fill([-24, 0, -24], [24, 9, 24], "minecraft:air");
    b.fill([-24, 10, -24], [24, 19, 24], "minecraft:air");
    b.fill([-24, 20, -24], [24, 29, 24], "minecraft:air");
    // North: the storage, open to the yard. A back wall of double chests four high with
    // an item frame on every pair, under a roof on posts.
    b.fill([-9, -1, -16], [8, -1, -9], "minecraft:cobblestone");
    b.fill([-9, 0, -15], [8, 3, -15], "minecraft:spruce_planks");
    b.fill([-9, 4, -16], [8, 4, -9], "minecraft:spruce_slab");
    for x in [-9, -3, 3, 8] {
        b.fill([x, 0, -9], [x, 3, -9], "minecraft:spruce_log");
    }
    let stored = [
        "cobblestone",
        "oak_log",
        "iron_ingot",
        "gold_ingot",
        "diamond",
        "redstone",
        "coal",
        "wheat",
        "bone",
        "string",
        "gunpowder",
        "rotten_flesh",
        "arrow",
        "leather",
        "sand",
        "glass",
    ];
    for y in 0..4 {
        for pair in 0..8 {
            let x = -8 + pair * 2;
            b.set([x, y, -14], "chest[facing=south,type=right]");
            b.set([x + 1, y, -14], "chest[facing=south,type=left]");
            let item = stored[((y * 8 + pair) % 16) as usize];
            b.summon(
                "item_frame",
                [f64::from(x) + 0.5, f64::from(y) + 0.5, -12.5],
                &format!(
                    "Facing:3b,Fixed:1b,Invulnerable:1b,Item:{{id:\"minecraft:{item}\",count:1}}"
                ),
            );
        }
    }
    // West of it: furnaces, a crafting corner, the enchanting table and its shelves.
    for (n, x) in (-16..-10).enumerate() {
        let kind = ["furnace", "blast_furnace", "smoker"][n % 3];
        b.set([x, 0, -14], &format!("{kind}[facing=south,lit=true]"));
        b.set(
            [x, 1, -14],
            &format!("{kind}[facing=south,lit={}]", n % 2 == 0),
        );
    }
    b.set([-17, 0, -14], "minecraft:crafting_table");
    b.set([-18, 0, -14], "minecraft:anvil[facing=east]");
    b.set([-19, 0, -14], "minecraft:brewing_stand");
    b.fill([-22, 0, -22], [-18, 1, -22], "minecraft:bookshelf");
    b.fill([-22, 0, -21], [-22, 1, -18], "minecraft:bookshelf");
    b.set([-20, 0, -20], "minecraft:enchanting_table");
    for (n, x) in (10..16).enumerate() {
        b.set(
            [x, 0, -14],
            &format!("barrel[facing={}]", if n % 2 == 0 { "south" } else { "up" }),
        );
    }
    b.set([17, 0, -14], "red_bed[facing=north,part=foot]");
    b.set([17, 0, -15], "red_bed[facing=north,part=head]");
    b.set([19, 0, -14], "blue_bed[facing=north,part=foot]");
    b.set([19, 0, -15], "blue_bed[facing=north,part=head]");
    // Armour kept on stands beside the storage.
    for n in 0..4u32 {
        let worn = equipment(&mut b, n, n % 2 == 0);
        b.summon(
            "armor_stand",
            [-8.5 + f64::from(n) * 5.5, 0.0, -10.5],
            &format!("Rotation:[0f,0f],ShowArms:1b,NoGravity:1b,{worn}"),
        );
    }
    // West: fields around water, a scarecrow, cane, a composter.
    b.fill(
        [-22, -1, -6],
        [-10, -1, 6],
        "minecraft:farmland[moisture=7]",
    );
    b.fill([-16, -1, -6], [-16, -1, 6], "minecraft:water");
    b.fill([-22, 0, -6], [-17, 0, 6], "minecraft:wheat[age=7]");
    b.fill([-15, 0, -6], [-13, 0, 6], "minecraft:carrots[age=7]");
    b.fill([-12, 0, -6], [-10, 0, 6], "minecraft:potatoes[age=7]");
    b.fill([-22, -1, 8], [-10, -1, 8], "minecraft:water");
    b.fill([-22, -1, 9], [-10, -1, 9], "minecraft:sand");
    b.fill([-22, 0, 9], [-10, 2, 9], "minecraft:sugar_cane");
    b.set([-9, 0, 7], "minecraft:composter[level=5]");
    b.fill([-19, 0, 0], [-19, 1, 0], "minecraft:oak_fence");
    b.summon(
        "armor_stand",
        [-18.5, 1.0, 0.5],
        "Rotation:[270f,0f],ShowArms:1b,NoGravity:1b,equipment:{head:{id:\"minecraft:carved_pumpkin\"},chest:{id:\"minecraft:leather_chestplate\"}}",
    );
    // East: two pens. Cows and sheep in one, pigs and chickens in the other.
    for (z0, z1) in [(-7, 1), (3, 11)] {
        b.fill([10, 0, z0], [22, 0, z0], "minecraft:oak_fence");
        b.fill([10, 0, z1], [22, 0, z1], "minecraft:oak_fence");
        b.fill([10, 0, z0], [10, 0, z1], "minecraft:oak_fence");
        b.fill([22, 0, z0], [22, 0, z1], "minecraft:oak_fence");
        b.set(
            [10, 0, (z0 + z1) / 2],
            "minecraft:oak_fence_gate[facing=east]",
        );
        b.set([16, 0, z0 + 1], "minecraft:hay_block");
        b.set([21, -1, z1 - 1], "minecraft:water");
    }
    for n in 0..40u32 {
        let (kind, z0) = match n % 4 {
            0 => ("cow", -6.0),
            1 => ("sheep", -6.0),
            2 => ("pig", 4.0),
            _ => ("chicken", 4.0),
        };
        let p = [
            11.5 + f64::from(b.pick(100)) / 10.0,
            0.0,
            z0 + 0.5 + f64::from(b.pick(60)) / 10.0,
        ];
        let colour = if kind == "sheep" {
            format!(",Color:{}b", b.pick(16))
        } else {
            String::new()
        };
        let yaw = b.pick(360);
        b.summon(
            kind,
            p,
            &format!("Rotation:[{yaw}f,0f],PersistenceRequired:1b{colour}"),
        );
    }
    // South: a row of villagers in stalls, each at its work block, behind a counter.
    let jobs = [
        ("librarian", "lectern[facing=north]"),
        ("farmer", "composter"),
        ("armorer", "blast_furnace[facing=north]"),
        ("cleric", "brewing_stand"),
        ("fletcher", "fletching_table"),
        ("toolsmith", "smithing_table"),
        ("weaponsmith", "grindstone[face=floor,facing=north]"),
        ("cartographer", "cartography_table"),
        ("mason", "stonecutter[facing=north]"),
        ("librarian", "lectern[facing=north]"),
    ];
    b.fill([-10, -1, 13], [10, -1, 17], "minecraft:oak_planks");
    b.fill([-10, 0, 17], [10, 2, 17], "minecraft:oak_planks");
    b.fill([-10, 3, 13], [10, 3, 17], "minecraft:oak_slab");
    for (n, (job, block)) in jobs.iter().enumerate() {
        let x = -9 + n as i32 * 2;
        b.fill([x - 1, 0, 14], [x - 1, 2, 16], "minecraft:oak_planks");
        b.set([x, 0, 14], "minecraft:oak_fence");
        b.set([x, 0, 16], block);
        b.summon(
            "villager",
            [f64::from(x) + 0.5, 0.0, 15.5],
            &format!(
                "Rotation:[180f,0f],PersistenceRequired:1b,VillagerData:{{type:\"minecraft:plains\",profession:\"minecraft:{job}\",level:{}}}",
                1 + n % 5
            ),
        );
    }
    b.fill([10, 0, 14], [10, 2, 16], "minecraft:oak_planks");
    // The yard: torches on posts, a campfire, pets, what was dropped, three friends.
    for n in 0..12 {
        let (x, z) = match n / 3 {
            0 => (-7 + (n % 3) * 7, -7),
            1 => (-7 + (n % 3) * 7, 11),
            2 => (-8, -3 + (n % 3) * 5),
            _ => (8, -3 + (n % 3) * 5),
        };
        b.set([x, 0, z], "minecraft:oak_fence");
        b.set([x, 1, z], "minecraft:torch");
    }
    b.set([4, 0, 6], "minecraft:campfire[lit=true]");
    b.fill(
        [3, 0, 8],
        [5, 0, 8],
        "minecraft:spruce_stairs[facing=north]",
    );
    for (kind, x, z) in [
        ("wolf", -3.5, 5.5),
        ("wolf", -2.5, 6.5),
        ("cat", 5.5, 4.5),
        ("cat", -5.5, -4.5),
    ] {
        b.summon(kind, [x, 0.0, z], "PersistenceRequired:1b");
    }
    for n in 0..16u32 {
        let p = [
            -6.0 + f64::from(b.pick(120)) / 10.0,
            0.2,
            -6.0 + f64::from(b.pick(160)) / 10.0,
        ];
        let item = stored[(n % 16) as usize];
        let count = 1 + b.pick(48);
        b.summon(
            "item",
            p,
            &format!(
                "Age:-32768s,PickupDelay:32767s,Item:{{id:\"minecraft:{item}\",count:{count}}}"
            ),
        );
    }
    for (n, (x, z, yaw)) in [(-12.5, -11.5, 180.0), (0.5, -8.5, 20.0), (6.5, 12.5, 200.0)]
        .into_iter()
        .enumerate()
    {
        figure(&mut b, n as u32 + 1, [x, 0.0, z], yaw, &[], false);
    }
    teams(&mut b);
    // The player: iron armour on, a shield, a full hotbar, thirty levels.
    for (slot, item) in [
        ("armor.head", "iron_helmet"),
        ("armor.chest", "iron_chestplate"),
        ("armor.legs", "iron_leggings"),
        ("armor.feet", "iron_boots"),
        ("weapon.offhand", "shield"),
        ("hotbar.0", "diamond_sword"),
        ("hotbar.1", "iron_pickaxe"),
        ("hotbar.2", "iron_axe"),
        ("hotbar.3", "bow"),
        ("hotbar.4", "cooked_beef 32"),
        ("hotbar.5", "torch 64"),
        ("hotbar.6", "cobblestone 64"),
        ("hotbar.7", "water_bucket"),
        ("hotbar.8", "oak_log 48"),
    ] {
        b.raw(format!(
            "item replace entity {} {slot} with minecraft:{item}",
            crate::game::player()
        ));
    }
    b.raw(format!("xp set {} 30 levels", crate::game::player()));
    let origin = b.origin;
    Scene {
        name: "base",
        motion: "spin",
        start: [
            f64::from(origin[0]) + 0.5,
            f64::from(origin[1]),
            f64::from(origin[2]) + 0.5,
        ],
        yaw: 0.0,
        pitch: 0.0,
        hover: false,
        probes: vec![b.block([-24, -1, -24]), b.block([24, -1, 24])],
        setup: b.commands,
        tick: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAWN: [f64; 3] = [4.0, 71.0, 2.0];

    #[test]
    fn every_named_scene_is_built_and_no_other() {
        for name in NAMES {
            let s = scene(name, SPAWN).unwrap();
            assert_eq!(s.name, *name);
            assert!(crate::routes::SCENES.contains(&s.motion), "{name}");
            assert!(!s.setup.is_empty() && !s.probes.is_empty(), "{name}");
        }
        assert!(scene("idle", SPAWN).is_none());
    }

    #[test]
    fn a_scene_is_the_same_commands_every_time_and_moves_with_the_spawn() {
        for name in NAMES {
            let (a, b) = (scene(name, SPAWN).unwrap(), scene(name, SPAWN).unwrap());
            assert_eq!(a.setup, b.setup, "{name}");
            assert_eq!(a.tick, b.tick, "{name}");
            let moved = scene(name, [SPAWN[0] + 100.0, SPAWN[1], SPAWN[2]]).unwrap();
            assert_eq!(moved.start[0], a.start[0] + 100.0, "{name}");
            assert_ne!(moved.setup, a.setup, "{name}");
        }
    }

    #[test]
    fn commands_fit_a_function_file() {
        for name in NAMES {
            let s = scene(name, SPAWN).unwrap();
            for command in s.setup.iter().chain(&s.tick) {
                assert!(!command.contains('\n'), "{name}: {command}");
                assert!(
                    !command.starts_with('/') && !command.starts_with('#'),
                    "{name}: {command}"
                );
                assert!(!command.ends_with('\\'), "{name}: {command}");
                // Braces and brackets close.
                for (open, close) in [('{', '}'), ('[', ']')] {
                    assert_eq!(
                        command.matches(open).count(),
                        command.matches(close).count(),
                        "{name}: {command}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_made_up_scenes_hold_what_they_say() {
        let count = |s: &Scene, what: &str| s.setup.iter().filter(|c| c.contains(what)).count();
        let crowd = scene("crowd", SPAWN).unwrap();
        assert_eq!(count(&crowd, "summon minecraft:mannequin"), 400);
        assert_eq!(count(&crowd, "minecraft:text_display"), 400);
        assert_eq!(count(&crowd, "\"walk\""), 200);
        assert_eq!(count(&crowd, "Glowing"), 0);
        // The glowing crowds are the crowd but for who glows: the same players, of whom
        // a larger number holds a smaller one's, half of them walking.
        let mut before: Vec<usize> = Vec::new();
        for (name, n) in [
            ("glow1", 1),
            ("glow10", 10),
            ("glow100", 100),
            ("glow400", 400),
        ] {
            let s = scene(name, SPAWN).unwrap();
            assert_eq!(s.name, name);
            assert_eq!(
                (s.start, s.motion, &s.tick),
                (crowd.start, crowd.motion, &crowd.tick)
            );
            let plain: Vec<String> = s.setup.iter().map(|c| c.replace(",\"glow\"", "")).collect();
            assert_eq!(plain[..plain.len() - 1], crowd.setup[..], "{name}");
            assert!(plain[plain.len() - 1].ends_with("{Glowing:1b}"), "{name}");
            let who: Vec<usize> = (0..s.setup.len())
                .filter(|&i| s.setup[i].contains("\"glow\""))
                .collect();
            assert_eq!(who.len(), n, "{name}");
            assert!(before.iter().all(|i| who.contains(i)), "{name}");
            let walking = who
                .iter()
                .filter(|&&i| s.setup[i].contains("\"walk\""))
                .count();
            assert!(
                walking.abs_diff(n - walking) <= 1,
                "{name}: {walking} of {n} walk"
            );
            before = who;
        }
        let mut order: Vec<u32> = glow_order().collect();
        assert_eq!(order[0], 190);
        order.sort_unstable();
        assert!(order.iter().copied().eq(0..CROWD));
        let blocks = scene("blocks", SPAWN).unwrap();
        // 25 rows of 53; the wall rows are four commands a place, the hanging two.
        assert_eq!(count(&blocks, "setblock"), 25 * 53 + 2 * 53 * 3 + 2 * 53);
        // Every place is within the 64 blocks block entities are drawn to.
        let far: [f64; 3] = [27.0 + 0.5, 14.0 + 1.62, 51.0 + 3.5];
        assert!((far[0] * far[0] + far[1] * far[1] + far[2] * far[2]).sqrt() < 64.0);
        let lobby = scene("lobby", SPAWN).unwrap();
        assert_eq!(count(&lobby, "name:\"Player"), 60);
        let base = scene("base", SPAWN).unwrap();
        assert_eq!(count(&base, "summon minecraft:villager"), 10);
        assert_eq!(count(&base, "summon minecraft:item_frame"), 32);
    }
}
