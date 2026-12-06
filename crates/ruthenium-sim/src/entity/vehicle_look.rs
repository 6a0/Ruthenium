//! What drawing needs of boats, rafts and minecarts: the hurt wobble `VehicleEntity` keeps in
//! its synched data, a boat's paddles and its bubble wobble (`AbstractBoat`), a minecart's
//! display block (`AbstractMinecart` and its kinds) and a TNT minecart's fuse
//! (`MinecartTNT`). Each counts on in the client's own tick as vanilla's does.
//!
//! None of it feeds back into physics or into what the client sends.

use ruthenium_data::v26_3::registries::Block;
use ruthenium_javamath::mth;

use super::rail::RailPatch;

/// `VehicleEntity`'s `DATA_ID_HURT`, `DATA_ID_HURTDIR` and `DATA_ID_DAMAGE`: how long it
/// still wobbles from a hit, which way, and how hard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hurt {
    pub time: i32,
    pub dir: i32,
    pub damage: f32,
}

impl Default for Hurt {
    /// `VehicleEntity.defineSynchedData`.
    fn default() -> Hurt {
        Hurt {
            time: 0,
            dir: 1,
            damage: 0.0,
        }
    }
}

impl Hurt {
    /// The start of `AbstractBoat.tick` and `AbstractMinecart.tick` (each side counts
    /// down its own copy).
    fn tick(&mut self) {
        if self.time > 0 {
            self.time -= 1;
        }
        if self.damage > 0.0 {
            self.damage -= 1.0;
        }
    }

    /// The wobble as the renderers take it (`extractRenderState`): the hurt time and the
    /// damage, each less the partial tick (the damage no less than nothing).
    pub fn at(&self, partial: f32) -> (f32, f32) {
        (self.time as f32 - partial, (self.damage - partial).max(0.0))
    }

    /// The turn about the model's x axis the wobble gives, in degrees
    /// (`sin(hurt) * hurt * damage / 10 * hurtDir`), none once the hurt time is over.
    pub fn wobble(hurt_time: f32, damage_time: f32, dir: i32) -> Option<f32> {
        (hurt_time > 0.0)
            .then(|| mth::sin(f64::from(hurt_time)) * hurt_time * damage_time / 10.0 * dir as f32)
    }
}

/// The wood a boat or raft is of (its type: `EntityType.OAK_BOAT` ...), which picks its
/// texture and model layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wood {
    Acacia,
    Bamboo,
    Birch,
    Cherry,
    DarkOak,
    Jungle,
    Mangrove,
    Oak,
    PaleOak,
    Poplar,
    Spruce,
}

impl Wood {
    pub const ALL: [Wood; 11] = [
        Wood::Acacia,
        Wood::Bamboo,
        Wood::Birch,
        Wood::Cherry,
        Wood::DarkOak,
        Wood::Jungle,
        Wood::Mangrove,
        Wood::Oak,
        Wood::PaleOak,
        Wood::Poplar,
        Wood::Spruce,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Wood::Acacia => "acacia",
            Wood::Bamboo => "bamboo",
            Wood::Birch => "birch",
            Wood::Cherry => "cherry",
            Wood::DarkOak => "dark_oak",
            Wood::Jungle => "jungle",
            Wood::Mangrove => "mangrove",
            Wood::Oak => "oak",
            Wood::PaleOak => "pale_oak",
            Wood::Poplar => "poplar",
            Wood::Spruce => "spruce",
        }
    }

    /// The wood of a boat type, by its key, and whether it carries a chest:
    /// `minecraft:<wood>_boat`, `<wood>_chest_boat`, `bamboo_raft`, `bamboo_chest_raft`.
    pub fn of(key: &str) -> Option<(Wood, bool)> {
        let name = key.strip_prefix("minecraft:")?;
        let (wood, chest) = if let Some(w) = name.strip_suffix("_chest_boat") {
            (w, true)
        } else if let Some(w) = name.strip_suffix("_boat") {
            (w, false)
        } else if let Some(w) = name.strip_suffix("_chest_raft") {
            (w, true)
        } else {
            (name.strip_suffix("_raft")?, false)
        };
        Some((Wood::ALL.into_iter().find(|w| w.name() == wood)?, chest))
    }
}

/// How far a paddle turns in a tick (`AbstractBoat.tick`, `PI / 8`).
#[allow(clippy::approx_constant)]
const PADDLE_STEP: f32 = 0.392_699_1;

/// A boat, raft or chest boat as drawing needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoatLook {
    pub wood: Wood,
    pub chest: bool,
    pub hurt: Hurt,
    /// `DATA_ID_PADDLE_LEFT` and `DATA_ID_PADDLE_RIGHT`.
    pub paddles: [bool; 2],
    /// `getControllingPassenger() != null`: a player sits in front, as of its last tick.
    pub controlled: bool,
    /// `paddlePositions`: how far each paddle has gone round.
    pub paddle_positions: [f32; 2],
    /// `DATA_ID_BUBBLE_TIME`.
    pub bubble_time: i32,
    bubble_multiplier: f32,
    /// `bubbleAngleO` and `bubbleAngle`: the bubble column's wobble, in degrees.
    pub bubble_angle: [f32; 2],
    /// `isUnderWater`, as of its last tick.
    pub under_water: bool,
}

impl BoatLook {
    pub(crate) fn new(wood: Wood, chest: bool) -> BoatLook {
        BoatLook {
            wood,
            chest,
            hurt: Hurt::default(),
            paddles: [false; 2],
            controlled: false,
            paddle_positions: [0.0; 2],
            bubble_time: 0,
            bubble_multiplier: 0.0,
            bubble_angle: [0.0; 2],
            under_water: false,
        }
    }

    /// `AbstractBoat.getPaddleState`: the paddle is in use while someone controls the
    /// boat.
    pub fn paddling(&self, side: usize) -> bool {
        self.paddles[side] && self.controlled
    }

    /// `AbstractBoat.getRowingTime`: how far round a paddle is drawn, `partial` into the
    /// tick; nothing for one at rest.
    pub fn rowing_time(&self, side: usize, partial: f32) -> f32 {
        if !self.paddling(side) {
            return 0.0;
        }
        let at = self.paddle_positions[side];
        clamped_lerp(partial, at - PADDLE_STEP, at)
    }

    /// `AbstractBoat.getBubbleAngle`.
    pub fn bubble_angle(&self, partial: f32) -> f32 {
        mth::lerp(partial, self.bubble_angle[0], self.bubble_angle[1])
    }

    /// The parts of `AbstractBoat.tick` drawing needs, on the client: the hurt counted
    /// down, the bubble column's wobble (`tickBubbleColumn`) and the paddles turned. A
    /// player sits in front (`controlled`); the boat is under water (its status this
    /// tick); `tick_count` is the boat's own, already counted for this tick.
    pub(crate) fn tick(&mut self, controlled: bool, under_water: bool, tick_count: i32) {
        self.hurt.tick();
        self.controlled = controlled;
        self.under_water = under_water;
        if self.bubble_time > 0 {
            self.bubble_multiplier += 0.05;
        } else {
            self.bubble_multiplier -= 0.1;
        }
        self.bubble_multiplier = self.bubble_multiplier.clamp(0.0, 1.0);
        self.bubble_angle[0] = self.bubble_angle[1];
        self.bubble_angle[1] =
            10.0 * mth::java_sin(0.5 * f64::from(tick_count)) as f32 * self.bubble_multiplier;
        for side in 0..2 {
            if self.paddling(side) {
                self.paddle_positions[side] += PADDLE_STEP;
            } else {
                self.paddle_positions[side] = 0.0;
            }
        }
    }

    /// `AbstractBoat.animateHurt`.
    pub(crate) fn animate_hurt(&mut self) {
        self.hurt.dir = -self.hurt.dir;
        self.hurt.time = 10;
        self.hurt.damage *= 11.0;
    }
}

/// `Mth.clampedLerp` (floats).
fn clamped_lerp(factor: f32, min: f32, max: f32) -> f32 {
    if factor < 0.0 {
        min
    } else if factor > 1.0 {
        max
    } else {
        mth::lerp(factor, min, max)
    }
}

/// Which minecart it is: what it carries unless its data says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CartKind {
    Plain,
    Chest,
    CommandBlock,
    Furnace,
    Hopper,
    Spawner,
    Tnt,
}

impl CartKind {
    /// The kind of a minecart type, by its key.
    pub fn of(key: &str) -> Option<CartKind> {
        Some(match key.strip_prefix("minecraft:")? {
            "minecart" => CartKind::Plain,
            "chest_minecart" => CartKind::Chest,
            "command_block_minecart" => CartKind::CommandBlock,
            "furnace_minecart" => CartKind::Furnace,
            "hopper_minecart" => CartKind::Hopper,
            "spawner_minecart" => CartKind::Spawner,
            "tnt_minecart" => CartKind::Tnt,
            _ => return None,
        })
    }

    /// `getDefaultDisplayOffset`: how high the block sits, in sixteenths.
    pub fn default_offset(self) -> i32 {
        match self {
            CartKind::Chest => 8,
            CartKind::Hopper => 1,
            _ => 6,
        }
    }
}

/// `MinecartTNT.fuse` before it is lit.
const UNLIT: i32 = -1;
/// `MinecartTNT.primeFuse`.
const FUSE: i32 = 80;

/// A minecart as drawing needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinecartLook {
    pub kind: CartKind,
    pub hurt: Hurt,
    /// `DATA_ID_CUSTOM_DISPLAY_BLOCK`: the block it shows instead of its own.
    pub custom_block: Option<u32>,
    /// `DATA_ID_DISPLAY_OFFSET`.
    pub offset: i32,
    /// A furnace minecart's `DATA_ID_FUEL`.
    pub fuel: bool,
    /// A TNT minecart's fuse: ticks until it goes off, or -1 (its own count: the server
    /// only says when it is lit, by entity event 70).
    pub fuse: i32,
    /// The server moves it the new way (`minecart_improvements`): it is drawn as it is
    /// turned, not along its rails.
    pub new_behaviour: bool,
    /// The rails about it, copied out of the level for each frame (the old way only).
    pub rails: Option<RailPatch>,
}

impl MinecartLook {
    pub(crate) fn new(kind: CartKind) -> MinecartLook {
        MinecartLook {
            kind,
            hurt: Hurt::default(),
            custom_block: None,
            offset: kind.default_offset(),
            fuel: false,
            fuse: UNLIT,
            new_behaviour: false,
            rails: None,
        }
    }

    /// `getDisplayBlockState`: the custom block, or the kind's own
    /// (`getDefaultDisplayBlockState`); air for a plain one.
    pub fn display_block(&self) -> u32 {
        if let Some(state) = self.custom_block {
            return state;
        }
        let with = |block: Block, values: &[(&str, &str)]| {
            let mut state = block.default_state();
            for (property, value) in values {
                state = state.with(property, value).unwrap_or(state);
            }
            state.id()
        };
        match self.kind {
            CartKind::Plain => Block::Air.default_state().id(),
            CartKind::Chest => with(Block::Chest, &[("facing", "north")]),
            CartKind::CommandBlock => with(Block::CommandBlock, &[]),
            CartKind::Furnace => with(
                Block::Furnace,
                &[
                    ("facing", "north"),
                    ("lit", if self.fuel { "true" } else { "false" }),
                ],
            ),
            CartKind::Hopper => with(Block::Hopper, &[]),
            CartKind::Spawner => with(Block::Spawner, &[]),
            CartKind::Tnt => with(Block::Tnt, &[]),
        }
    }

    /// `TntMinecartRenderer.extractRenderState`: the ticks the fuse has left, `partial`
    /// into the tick, or -1 while it is not lit.
    pub fn fuse_left(&self, partial: f32) -> f32 {
        if self.fuse > UNLIT {
            self.fuse as f32 - partial + 1.0
        } else {
            -1.0
        }
    }

    /// `AbstractMinecart.tick` and `MinecartTNT.tick`'s count.
    pub(crate) fn tick(&mut self) {
        self.hurt.tick();
        if self.kind == CartKind::Tnt && self.fuse > 0 {
            self.fuse -= 1;
        }
    }

    /// `MinecartTNT.handleEntityEvent` 70: the fuse is lit.
    pub(crate) fn entity_event(&mut self, event: u8) {
        if self.kind == CartKind::Tnt && event == 70 {
            self.fuse = FUSE;
        }
    }

    /// `AbstractMinecart.animateHurt`.
    pub(crate) fn animate_hurt(&mut self) {
        self.hurt.dir = -self.hurt.dir;
        self.hurt.time = 10;
        self.hurt.damage += self.hurt.damage * 10.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boat_types_say_their_wood() {
        assert_eq!(Wood::of("minecraft:oak_boat"), Some((Wood::Oak, false)));
        assert_eq!(
            Wood::of("minecraft:pale_oak_chest_boat"),
            Some((Wood::PaleOak, true))
        );
        assert_eq!(
            Wood::of("minecraft:bamboo_raft"),
            Some((Wood::Bamboo, false))
        );
        assert_eq!(
            Wood::of("minecraft:bamboo_chest_raft"),
            Some((Wood::Bamboo, true))
        );
        assert_eq!(
            Wood::of("minecraft:poplar_boat"),
            Some((Wood::Poplar, false))
        );
        assert_eq!(Wood::of("minecraft:minecart"), None);
        assert_eq!(Wood::of("minecraft:boat"), None);
    }

    #[test]
    fn a_hit_wobbles_for_ten_ticks_less_and_less() {
        let mut h = Hurt {
            time: 10,
            dir: -1,
            damage: 20.0,
        };
        h.tick();
        assert_eq!((h.time, h.damage), (9, 19.0));
        assert_eq!(h.at(0.25), (8.75, 18.75));
        // Past its end it no longer turns; the damage stops at nothing.
        assert_eq!(Hurt::wobble(-0.5, 3.0, 1), None);
        let h = Hurt {
            time: 0,
            dir: 1,
            damage: 0.5,
        };
        assert_eq!(h.at(0.75).1, 0.0);
        // Two ticks left of a hit of ten: a turn of sin(2) * 2 degrees, the other way.
        let turn = Hurt::wobble(2.0, 10.0, -1).unwrap();
        assert!((turn + mth::sin(2.0) * 2.0).abs() < 1e-6, "{turn}");
    }

    #[test]
    fn paddles_turn_only_while_a_player_steers() {
        let mut b = BoatLook {
            paddles: [true, false],
            ..BoatLook::new(Wood::Oak, false)
        };
        b.tick(false, false, 1);
        assert_eq!(b.paddle_positions, [0.0, 0.0]);
        assert_eq!(b.rowing_time(0, 0.5), 0.0);
        b.tick(true, false, 2);
        b.tick(true, false, 3);
        assert_eq!(b.paddle_positions, [PADDLE_STEP + PADDLE_STEP, 0.0]);
        // Between last tick's place and this one's.
        assert_eq!(b.rowing_time(0, 0.0), PADDLE_STEP);
        assert_eq!(b.rowing_time(0, 1.0), PADDLE_STEP + PADDLE_STEP);
        assert_eq!(b.rowing_time(1, 0.5), 0.0);
        // Let go, a paddle is back at rest at once.
        b.paddles = [false, false];
        b.tick(true, false, 4);
        assert_eq!(b.paddle_positions, [0.0, 0.0]);
    }

    #[test]
    fn a_bubble_column_rocks_the_boat_in_and_out() {
        let mut b = BoatLook {
            bubble_time: 60,
            ..BoatLook::new(Wood::Oak, false)
        };
        let mut want = 0.0f32;
        for t in 1..=4 {
            b.tick(false, false, t);
            want += 0.05;
        }
        // Up by a twentieth a tick...
        assert_eq!(b.bubble_multiplier, want);
        assert_eq!(
            b.bubble_angle[1],
            10.0 * mth::java_sin(0.5 * 4.0) as f32 * want
        );
        for t in 5..=30 {
            b.tick(false, false, t);
        }
        // ...to the full swing.
        assert_eq!(b.bubble_multiplier, 1.0);
        let want = 10.0 * mth::java_sin(0.5 * 30.0) as f32;
        assert_eq!(b.bubble_angle[1], want);
        assert_eq!(b.bubble_angle(0.0), b.bubble_angle[0]);
        b.bubble_time = 0;
        for t in 31..=40 {
            b.tick(false, false, t);
        }
        assert_eq!(b.bubble_multiplier, 0.0);
        assert_eq!(b.bubble_angle[1], 0.0);
    }

    #[test]
    fn minecarts_carry_their_kinds_block_unless_told_otherwise() {
        let name = |s: u32| {
            ruthenium_data::v26_3::blocks::BlockState::from_id(s)
                .unwrap()
                .to_string()
        };
        let mut furnace = MinecartLook::new(CartKind::Furnace);
        assert_eq!(
            name(furnace.display_block()),
            "minecraft:furnace[facing=north,lit=false]"
        );
        furnace.fuel = true;
        assert_eq!(
            name(furnace.display_block()),
            "minecraft:furnace[facing=north,lit=true]"
        );
        assert!(name(MinecartLook::new(CartKind::Chest).display_block()).contains("facing=north"));
        assert_eq!(
            name(MinecartLook::new(CartKind::Plain).display_block()),
            "minecraft:air"
        );
        assert_eq!(MinecartLook::new(CartKind::Hopper).offset, 1);
        assert_eq!(MinecartLook::new(CartKind::Chest).offset, 8);
        assert_eq!(MinecartLook::new(CartKind::Tnt).offset, 6);
        let mut custom = MinecartLook::new(CartKind::Hopper);
        let stone = Block::Stone.default_state().id();
        custom.custom_block = Some(stone);
        assert_eq!(custom.display_block(), stone);
    }

    #[test]
    fn a_tnt_minecart_counts_down_once_lit() {
        let mut t = MinecartLook::new(CartKind::Tnt);
        t.tick();
        assert_eq!((t.fuse, t.fuse_left(0.5)), (-1, -1.0));
        t.entity_event(70);
        t.tick();
        assert_eq!(t.fuse, 79);
        assert_eq!(t.fuse_left(0.25), 79.75);
        // Other minecarts don't light.
        let mut plain = MinecartLook::new(CartKind::Plain);
        plain.entity_event(70);
        assert_eq!(plain.fuse, -1);
    }
}
