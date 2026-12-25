//! Block entities kept only for drawing: a beacon's beam (`BeaconBlockEntity.tick`, which
//! the client runs as the server does), a conduit's activity
//! (`ConduitBlockEntity.clientTick`), a bell's swing and a decorated pot's wobble (their
//! block events).

use std::sync::{Arc, OnceLock};

use ruthenium_data::v26_3::blocks::{BlockState, STATE_COUNT};

use super::{BlockEntities, Data, Pos};
use crate::block::state;
use crate::direction::Direction;
use crate::item::{DYE_COLOURS, DYE_NAMES};

/// What a beacon and a conduit read of the level around them.
pub trait Surroundings {
    fn state(&self, pos: Pos) -> u32;
    /// `getHeight(Heightmap.Types.WORLD_SURFACE, x, z)`: one above the highest block that
    /// is not air.
    fn surface(&self, x: i32, z: i32) -> i32;
    fn min_y(&self) -> i32;
    fn in_tag(&self, state: u32, tag: &str) -> bool;
    fn light_dampening(&self, state: u32) -> u8;
    /// `isWaterAt`: water, still or flowing, in a block of its own or in another.
    fn is_water(&self, state: u32) -> bool;
}

/// `BeaconBeamBlock.getColor`: the dye of a block that colours the beam going through it
/// (the beacon itself, which is white, stained glass and its panes).
pub fn beam_dye(state: u32) -> Option<u8> {
    static DYES: OnceLock<Vec<u8>> = OnceLock::new();
    let dyes = DYES.get_or_init(|| {
        (0..STATE_COUNT as u32)
            .map(|id| {
                let name = BlockState::from_id(id).map_or("", |s| s.block().name());
                let name = name.strip_prefix("minecraft:").unwrap_or("");
                if name == "beacon" {
                    return 1;
                }
                name.strip_suffix("_stained_glass_pane")
                    .or_else(|| name.strip_suffix("_stained_glass"))
                    .and_then(|dye| DYE_NAMES.iter().position(|n| *n == dye))
                    .map_or(0, |i| i as u8 + 1)
            })
            .collect()
    });
    dyes.get(state as usize)?.checked_sub(1)
}

/// `BeaconBeamOwner.Section`: a stretch of a beam in one colour (0xRRGGBB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeamSection {
    pub colour: u32,
    pub height: i32,
}

/// `ARGB.average` of two opaque colours: each channel's mean, rounded down.
fn average(a: u32, b: u32) -> u32 {
    let channel = |shift: u32| ((((a >> shift) & 0xFF) + ((b >> shift) & 0xFF)) / 2) << shift;
    channel(16) | channel(8) | channel(0)
}

/// `BeaconBlockEntity`: the beam, which the client finds for itself ten blocks a tick, and
/// the pyramid's levels, which it counts every 80 ticks once there is a beam.
#[derive(Debug, Clone, Default)]
pub struct Beacon {
    /// `beamSections`: the beam as last found whole; none for an empty one.
    beam: Option<Arc<[BeamSection]>>,
    /// `checkingBeamSections`: the one being found.
    checking: Vec<BeamSection>,
    levels: i32,
    /// `lastCheckY`; below the level before a pass starts.
    last_check_y: Option<i32>,
}

impl Beacon {
    /// `getBeamSections`: the beam, which a beacon without a pyramid has none of.
    pub fn beam(&self) -> Option<&Arc<[BeamSection]>> {
        self.beam.as_ref().filter(|_| self.levels != 0)
    }

    /// `getLevels`.
    pub fn levels(&self) -> i32 {
        self.levels
    }

    /// `BeaconBlockEntity.tick`, without what only the server does (effects, sounds).
    pub fn tick(&mut self, pos: Pos, game_time: i64, level: &impl Surroundings) {
        let [x, y, z] = pos;
        let start = match self.last_check_y {
            Some(last) if last >= y => last + 1,
            _ => {
                self.checking.clear();
                self.last_check_y = Some(y - 1);
                y
            }
        };
        let surface = level.surface(x, z);
        let mut reached = start - 1;
        for check in start..start + 10 {
            if check > surface {
                break;
            }
            let state = level.state([x, check, z]);
            if let Some(dye) = beam_dye(state) {
                let colour = DYE_COLOURS[usize::from(dye)];
                // (The first two always start a stretch: the beacon's own white, and
                // the first glass over it unmixed.)
                let stretches = self.checking.len();
                match self.checking.last_mut() {
                    Some(last) if stretches > 1 && last.colour == colour => last.height += 1,
                    Some(last) if stretches > 1 => {
                        let colour = average(last.colour, colour);
                        self.checking.push(BeamSection { colour, height: 1 });
                    }
                    _ => self.checking.push(BeamSection { colour, height: 1 }),
                }
            } else {
                let blocked =
                    level.light_dampening(state) >= 15 && !state::is(state, "minecraft:bedrock");
                match self.checking.last_mut() {
                    Some(last) if !blocked => last.height += 1,
                    _ => {
                        self.checking.clear();
                        reached = surface;
                        break;
                    }
                }
            }
            reached = check;
        }
        self.last_check_y = Some(reached);
        if game_time % 80 == 0 && self.beam.is_some() {
            self.levels = base_levels(pos, level);
        }
        if reached >= surface {
            self.last_check_y = None;
            let same = match &self.beam {
                Some(beam) => **beam == *self.checking,
                None => self.checking.is_empty(),
            };
            if !same {
                self.beam = (!self.checking.is_empty()).then(|| Arc::from(&self.checking[..]));
            }
        }
    }
}

/// `BeaconBlockEntity.updateBase`: how many layers of the pyramid under a beacon are
/// whole, each a square of `beacon_base_blocks` one wider all round than the one over it.
fn base_levels([x, y, z]: Pos, level: &impl Surroundings) -> i32 {
    let mut levels = 0;
    for step in 1..=4 {
        let ly = y - step;
        if ly < level.min_y() {
            break;
        }
        let whole = (x - step..=x + step).all(|lx| {
            (z - step..=z + step)
                .all(|lz| level.in_tag(level.state([lx, ly, lz]), "minecraft:beacon_base_blocks"))
        });
        if !whole {
            break;
        }
        levels = step;
    }
    levels
}

/// A beacon's beam for drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct BeaconRecord {
    pub pos: Pos,
    pub sections: Arc<[BeamSection]>,
}

/// `ConduitBlockEntity` as its client ticker keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Conduit {
    pub tick_count: i32,
    /// The ticks it has been active for (`activeRotation`).
    pub active_rotation: f32,
    pub active: bool,
    /// Whether its frame is large enough to attack (`isHunting`): its eye is open.
    pub hunting: bool,
}

impl Conduit {
    /// `ConduitBlockEntity.clientTick`, without its particles.
    pub fn tick(&mut self, pos: Pos, game_time: i64, level: &impl Surroundings) {
        self.tick_count = self.tick_count.wrapping_add(1);
        if game_time % 40 == 0 {
            let frame = conduit_frame(pos, level);
            self.active = frame >= 16;
            self.hunting = frame >= 42;
        }
        if self.active {
            self.active_rotation += 1.0;
        }
    }
}

/// `ConduitBlockEntity.updateShape`: the blocks of a conduit's frame that are there (in
/// the `conduit_effect_block` tag, on the three rings two blocks out), none unless the
/// three blocks cubed around it are all water.
fn conduit_frame([x, y, z]: Pos, level: &impl Surroundings) -> usize {
    let near = -1..=1;
    for ox in near.clone() {
        for oy in near.clone() {
            for oz in near.clone() {
                if !level.is_water(level.state([x + ox, y + oy, z + oz])) {
                    return 0;
                }
            }
        }
    }
    let mut found = 0;
    for ox in -2i32..=2 {
        for oy in -2i32..=2 {
            for oz in -2i32..=2 {
                let (ax, ay, az) = (ox.abs(), oy.abs(), oz.abs());
                let ring = ox == 0 && (ay == 2 || az == 2)
                    || oy == 0 && (ax == 2 || az == 2)
                    || oz == 0 && (ax == 2 || ay == 2);
                if (ax > 1 || ay > 1 || az > 1)
                    && ring
                    && level.in_tag(
                        level.state([x + ox, y + oy, z + oz]),
                        "minecraft:conduit_effect_block",
                    )
                {
                    found += 1;
                }
            }
        }
    }
    found
}

/// A conduit for drawing: its state after the last tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConduitRecord {
    pub pos: Pos,
    pub conduit: Conduit,
}

impl ConduitRecord {
    /// `getActiveRotation` as `ConduitRenderer.extractRenderState` asks for it: only an
    /// active one turns within a tick.
    pub fn rotation(&self, partial: f32) -> f32 {
        let within = if self.conduit.active { partial } else { 0.0 };
        (self.conduit.active_rotation + within) * -0.0375
    }

    /// `animTime`.
    pub fn time(&self, partial: f32) -> f32 {
        self.conduit.tick_count as f32 + partial
    }

    /// `animationPhase`: which way its wind blows, another every 66 ticks.
    pub fn phase(&self) -> i32 {
        self.conduit.tick_count / 66 % 3
    }
}

/// How long a rung bell swings, in ticks (`BellBlockEntity.DURATION`).
const BELL_TICKS: i32 = 50;

/// A swinging bell for drawing: the ticks since it was rung and the way it was pushed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BellRecord {
    pub pos: Pos,
    pub ticks: i32,
    pub direction: Direction,
}

/// A decorated pot's wobble for drawing (`DecoratedPotBlockEntity.WobbleStyle`): when it
/// started, in the level's time, and whether it is the one for something put in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PotWobble {
    pub pos: Pos,
    pub started: i64,
    pub positive: bool,
}

impl PotWobble {
    /// `WobbleStyle.duration`, in ticks.
    pub fn duration(&self) -> i32 {
        if self.positive { 7 } else { 10 }
    }

    /// `DecoratedPotRenderer.extractRenderState`'s `wobbleProgress`: it wobbles from 0 to 1.
    pub fn progress(&self, game_time: i64, partial: f32) -> f32 {
        ((game_time - self.started) as f32 + partial) / self.duration() as f32
    }
}

/// A block a piston moves, for drawing (`PistonMovingBlockEntity`): where it is going, and
/// how far it had come at the last tick and has now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PistonRecord {
    pub pos: Pos,
    /// The state on its way ([`MovingPiston::moved`]).
    pub moved: u32,
    /// The piston's facing.
    pub direction: Direction,
    pub extending: bool,
    /// The piston's own head or base.
    pub source: bool,
    pub old: f32,
    pub now: f32,
}

impl PistonRecord {
    /// `getProgress`: between the last tick and this one.
    pub fn progress(&self, partial: f32) -> f32 {
        self.old + partial.min(1.0) * (self.now - self.old)
    }

    /// `getXOff` and the others: how far the block is from [`Self::pos`].
    pub fn offset(&self, progress: f32) -> [f32; 3] {
        let along = if self.extending {
            progress - 1.0
        } else {
            1.0 - progress
        };
        self.direction.normal().map(|n| n as f32 * along)
    }

    /// Where it came from: its place against `getMovementDirection`.
    pub fn from(&self) -> Pos {
        if self.extending {
            self.direction.opposite().step(self.pos)
        } else {
            self.direction.step(self.pos)
        }
    }
}

impl BlockEntities {
    /// Every block a piston moves, by position.
    pub fn pistons(&self, out: &mut Vec<PistonRecord>) {
        out.clear();
        out.extend(self.entries.iter().filter_map(|(&pos, e)| match &e.data {
            Data::Piston(p) => Some(PistonRecord {
                pos,
                moved: p.moved,
                direction: p.direction,
                extending: p.extending,
                source: p.source,
                old: p.progress_o,
                now: p.progress,
            }),
            _ => None,
        }));
        out.sort_unstable_by_key(|p| p.pos);
    }

    /// `BellBlockEntity.triggerEvent`: rung, pushed the way of a direction's id.
    pub fn bell_event(&mut self, pos: Pos, b0: u8, b1: u8) {
        if b0 == 1
            && let Some(direction) = Direction::from_id(b1 % 6)
        {
            self.bells.insert(pos, (0, direction));
        }
    }

    /// `DecoratedPotBlockEntity.triggerEvent`: it wobbles from now on, in a style's way.
    pub fn pot_event(&mut self, pos: Pos, b0: u8, b1: u8, game_time: i64) {
        if b0 == 1 && b1 < 2 {
            self.wobbles.insert(pos, (game_time, b1 == 0));
        }
    }

    /// `BellBlockEntity.tick` of every swinging bell, and the wobbles that are over go.
    pub(crate) fn tick_swings(&mut self, game_time: i64) {
        self.bells.retain(|_, (ticks, _)| {
            *ticks += 1;
            *ticks < BELL_TICKS
        });
        self.wobbles.retain(|&pos, &mut (started, positive)| {
            let wobble = PotWobble {
                pos,
                started,
                positive,
            };
            (0..=i64::from(wobble.duration())).contains(&(game_time - started))
        });
    }

    /// Every swinging bell, by position.
    pub fn bells(&self, out: &mut Vec<BellRecord>) {
        out.clear();
        out.extend(
            self.bells
                .iter()
                .map(|(&pos, &(ticks, direction))| BellRecord {
                    pos,
                    ticks,
                    direction,
                }),
        );
        out.sort_unstable_by_key(|b| b.pos);
    }

    /// Every wobbling pot, by position.
    pub fn pot_wobbles(&self, out: &mut Vec<PotWobble>) {
        out.clear();
        out.extend(
            self.wobbles
                .iter()
                .map(|(&pos, &(started, positive))| PotWobble {
                    pos,
                    started,
                    positive,
                }),
        );
        out.sort_unstable_by_key(|w| w.pos);
    }

    /// Every conduit, by position, and every beacon that has a beam.
    pub fn conduits_and_beacons(
        &self,
        conduits: &mut Vec<ConduitRecord>,
        beacons: &mut Vec<BeaconRecord>,
    ) {
        conduits.clear();
        beacons.clear();
        for (&pos, e) in &self.entries {
            match &e.data {
                Data::Conduit(conduit) => conduits.push(ConduitRecord {
                    pos,
                    conduit: *conduit,
                }),
                Data::Beacon(beacon) => {
                    if let Some(sections) = beacon.beam() {
                        // (The same beam as last time is the same record.)
                        beacons.push(BeaconRecord {
                            pos,
                            sections: Arc::clone(sections),
                        });
                    }
                }
                _ => {}
            }
        }
        conduits.sort_unstable_by_key(|c| c.pos);
        beacons.sort_unstable_by_key(|b| b.pos);
    }

    /// The beacon at `pos`, taken out to tick against the level it is in
    /// ([`Self::put_back`]).
    pub(crate) fn take_beacon(&mut self, pos: Pos) -> Option<Beacon> {
        match self.get_mut(pos) {
            Some(Data::Beacon(b)) => Some(std::mem::take(b)),
            _ => None,
        }
    }

    /// The conduit at `pos`.
    pub(crate) fn conduit(&self, pos: Pos) -> Option<Conduit> {
        match self.get(pos) {
            Some(Data::Conduit(c)) => Some(*c),
            _ => None,
        }
    }

    /// Puts a ticked beacon or conduit back where it was taken from.
    pub(crate) fn put_back(&mut self, pos: Pos, data: Data) {
        if let Some(at) = self.get_mut(pos)
            && at.kind() == data.kind()
        {
            *at = data;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A level of air over a floor, with the blocks a test sets.
    #[derive(Default)]
    struct Blocks {
        set: HashMap<Pos, u32>,
        base: Vec<u32>,
        frame: Vec<u32>,
        opaque: Vec<u32>,
        water: Vec<u32>,
    }

    impl Surroundings for Blocks {
        fn state(&self, pos: Pos) -> u32 {
            self.set.get(&pos).copied().unwrap_or(0)
        }
        fn surface(&self, x: i32, z: i32) -> i32 {
            self.set
                .iter()
                .filter(|(p, s)| p[0] == x && p[2] == z && **s != 0)
                .map(|(p, _)| p[1] + 1)
                .max()
                .unwrap_or(self.min_y())
        }
        fn min_y(&self) -> i32 {
            -64
        }
        fn in_tag(&self, state: u32, tag: &str) -> bool {
            match tag {
                "minecraft:beacon_base_blocks" => self.base.contains(&state),
                "minecraft:conduit_effect_block" => self.frame.contains(&state),
                _ => false,
            }
        }
        fn light_dampening(&self, state: u32) -> u8 {
            if self.opaque.contains(&state) { 15 } else { 0 }
        }
        fn is_water(&self, state: u32) -> bool {
            self.water.contains(&state)
        }
    }

    fn state(name: &str) -> u32 {
        (0..STATE_COUNT as u32)
            .find(|&id| BlockState::from_id(id).unwrap().block().name() == name)
            .unwrap_or_else(|| panic!("{name}"))
    }

    fn ticked(beacon: &mut Beacon, pos: Pos, level: &Blocks, ticks: std::ops::Range<i64>) {
        for t in ticks {
            beacon.tick(pos, t, level);
        }
    }

    #[test]
    fn beams_are_coloured_by_what_they_go_through() {
        assert_eq!(beam_dye(state("minecraft:beacon")), Some(0));
        assert_eq!(beam_dye(state("minecraft:red_stained_glass")), Some(14));
        assert_eq!(
            beam_dye(state("minecraft:light_blue_stained_glass_pane")),
            Some(3)
        );
        assert_eq!(beam_dye(state("minecraft:glass")), None);
        assert_eq!(beam_dye(state("minecraft:tinted_glass")), None);
        assert_eq!(beam_dye(0), None);
        // Each channel's mean, rounded down.
        assert_eq!(average(0xFF_0003, 0x01_0100), 0x80_0001);
    }

    #[test]
    fn a_beacon_finds_its_beam_and_its_pyramid() {
        let (iron, stone) = (state("minecraft:iron_block"), state("minecraft:stone"));
        let (red, blue) = (
            state("minecraft:red_stained_glass"),
            state("minecraft:blue_stained_glass_pane"),
        );
        let mut level = Blocks {
            base: vec![iron],
            opaque: vec![stone, state("minecraft:bedrock")],
            ..Blocks::default()
        };
        let pos = [0, 10, 0];
        level.set.insert(pos, state("minecraft:beacon"));
        for x in -1..=1 {
            for z in -1..=1 {
                level.set.insert([x, 9, z], iron);
            }
        }
        let mut b = Beacon::default();
        // The beam is whole after the first tick (two blocks: the beacon, the air over
        // it), but shows only once the pyramid was counted, at a tick that 80 divides.
        ticked(&mut b, pos, &level, 1..80);
        assert_eq!((b.levels(), b.beam()), (0, None));
        ticked(&mut b, pos, &level, 80..81);
        let white = DYE_COLOURS[0];
        assert_eq!(b.levels(), 1);
        assert_eq!(
            b.beam().map(|s| s.to_vec()),
            Some(vec![BeamSection {
                colour: white,
                height: 2
            }])
        );
        // Glass colours it: the first unmixed, the next mixed with what is below it,
        // more of the same makes its stretch longer, and air goes with the last.
        level.set.insert([0, 12, 0], red);
        level.set.insert([0, 13, 0], blue);
        level.set.insert([0, 14, 0], blue);
        level.set.insert([0, 40, 0], state("minecraft:glass"));
        ticked(&mut b, pos, &level, 81..90);
        let mixed = average(DYE_COLOURS[14], DYE_COLOURS[11]);
        let section = |colour, height| BeamSection { colour, height };
        assert_eq!(
            b.beam().map(|s| s.to_vec()),
            Some(vec![
                section(white, 2),
                section(DYE_COLOURS[14], 1),
                section(mixed, 1),
                // One more of blue: mixed again with the stretch below, which is not
                // blue itself.
                section(average(mixed, DYE_COLOURS[11]), 28),
            ])
        );
        // Bedrock lets it through, anything else as dark stops it; then there is no
        // beam, though the pyramid still stands.
        level.set.insert([0, 20, 0], state("minecraft:bedrock"));
        ticked(&mut b, pos, &level, 90..100);
        assert!(b.beam().is_some());
        level.set.insert([0, 20, 0], stone);
        ticked(&mut b, pos, &level, 100..110);
        assert_eq!((b.levels(), b.beam()), (1, None));
        // Open again the beam is back, and the next count finds the pyramid broken.
        level.set.remove(&[0, 20, 0]);
        level.set.remove(&[1, 9, 1]);
        ticked(&mut b, pos, &level, 110..161);
        assert_eq!(b.levels(), 0);
        assert_eq!(b.beam(), None);
    }

    #[test]
    fn the_same_beam_is_kept_as_it_is() {
        let mut level = Blocks {
            base: vec![state("minecraft:iron_block")],
            ..Blocks::default()
        };
        let pos = [3, 0, 3];
        level.set.insert(pos, state("minecraft:beacon"));
        for x in 2..=4 {
            for z in 2..=4 {
                level.set.insert([x, -1, z], level.base[0]);
            }
        }
        let mut b = Beacon::default();
        ticked(&mut b, pos, &level, 0..81);
        let first = Arc::clone(b.beam().unwrap());
        ticked(&mut b, pos, &level, 81..200);
        assert!(Arc::ptr_eq(&first, b.beam().unwrap()));
    }

    #[test]
    fn a_pyramid_has_up_to_four_whole_layers() {
        let gold = state("minecraft:gold_block");
        let mut level = Blocks {
            base: vec![gold],
            ..Blocks::default()
        };
        let pos = [0, 0, 0];
        assert_eq!(base_levels(pos, &level), 0);
        for step in 1..=5 {
            for x in -step..=step {
                for z in -step..=step {
                    level.set.insert([x, -step, z], gold);
                }
            }
            assert_eq!(base_levels(pos, &level), step.min(4));
        }
        // A hole in a layer ends the count over it.
        level.set.insert([3, -3, -3], 0);
        assert_eq!(base_levels(pos, &level), 2);
        // No layer below the level's bottom.
        assert_eq!(base_levels([0, -64, 0], &level), 0);
    }

    #[test]
    fn a_conduit_is_active_in_water_within_a_frame() {
        let (water, prismarine) = (state("minecraft:water"), state("minecraft:prismarine"));
        let mut level = Blocks {
            water: vec![water],
            frame: vec![prismarine],
            ..Blocks::default()
        };
        let pos = [0, 0, 0];
        let ring = |level: &mut Blocks, of: fn(i32, i32) -> Pos| {
            for a in -2i32..=2 {
                for b in -2i32..=2 {
                    if a.abs() == 2 || b.abs() == 2 {
                        level.set.insert(of(a, b), prismarine);
                    }
                }
            }
        };
        ring(&mut level, |a, b| [a, 0, b]);
        // A whole ring of 16 is enough, but not without water all round.
        assert_eq!(conduit_frame(pos, &level), 0);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    level.set.insert([x, y, z], water);
                }
            }
        }
        assert_eq!(conduit_frame(pos, &level), 16);
        let mut c = Conduit::default();
        c.tick(pos, 39, &level);
        assert_eq!((c.tick_count, c.active, c.active_rotation), (1, false, 0.0));
        c.tick(pos, 40, &level);
        assert_eq!((c.active, c.hunting, c.active_rotation), (true, false, 1.0));
        let record = ConduitRecord { pos, conduit: c };
        assert_eq!(record.rotation(0.5), 1.5 * -0.0375);
        assert_eq!((record.time(0.5), record.phase()), (2.5, 0));
        // All three rings share their corners: 42 blocks, and it hunts.
        ring(&mut level, |a, b| [a, b, 0]);
        ring(&mut level, |a, b| [0, a, b]);
        assert_eq!(conduit_frame(pos, &level), 42);
        c.tick(pos, 80, &level);
        assert!(c.active && c.hunting);
        // One less and it only shines; a block of the frame's kind elsewhere is none.
        level.set.insert([2, 2, 0], 0);
        level.set.insert([2, 2, 2], prismarine);
        assert_eq!(conduit_frame(pos, &level), 41);
        // Out of the water it rests, and no longer turns within a tick.
        level.set.insert([1, 1, 1], 0);
        c.tick(pos, 120, &level);
        assert!(!c.active && !c.hunting);
        let record = ConduitRecord { pos, conduit: c };
        assert_eq!(record.rotation(0.5), c.active_rotation * -0.0375);
        // Its wind turns every 66 ticks.
        let later = Conduit {
            tick_count: 66 * 5 + 1,
            ..c
        };
        assert_eq!(
            ConduitRecord {
                pos,
                conduit: later
            }
            .phase(),
            2
        );
    }

    #[test]
    fn bells_swing_for_fifty_ticks_and_pots_wobble_for_their_styles() {
        let mut b = BlockEntities::default();
        let (mut bells, mut wobbles) = (Vec::new(), Vec::new());
        // Other events are nothing.
        b.bell_event([1, 2, 3], 0, 2);
        b.pot_event([4, 5, 6], 1, 2, 100);
        b.pot_event([4, 5, 6], 0, 0, 100);
        b.bells(&mut bells);
        b.pot_wobbles(&mut wobbles);
        assert!(bells.is_empty() && wobbles.is_empty());
        b.bell_event([1, 2, 3], 1, 5);
        b.pot_event([4, 5, 6], 1, 0, 100);
        b.pot_event([7, 5, 6], 1, 1, 100);
        b.bells(&mut bells);
        assert_eq!(
            bells,
            [BellRecord {
                pos: [1, 2, 3],
                ticks: 0,
                direction: Direction::East
            }]
        );
        for t in 101..=107 {
            b.tick_swings(t);
        }
        b.bells(&mut bells);
        b.pot_wobbles(&mut wobbles);
        assert_eq!(bells[0].ticks, 7);
        assert_eq!(wobbles.len(), 2);
        assert_eq!(wobbles[0].progress(107, 0.0), 1.0);
        assert_eq!(wobbles[1].progress(105, 0.5), 0.55);
        // The one put into is over after 7 ticks, the other after 10.
        b.tick_swings(108);
        b.pot_wobbles(&mut wobbles);
        assert_eq!(
            wobbles.iter().map(|w| w.pos).collect::<Vec<_>>(),
            [[7, 5, 6]]
        );
        // Rung again, a bell starts over; it is still after 50 ticks.
        b.bell_event([1, 2, 3], 1, 2);
        for t in 109..158 {
            b.tick_swings(t);
        }
        b.bells(&mut bells);
        b.pot_wobbles(&mut wobbles);
        assert_eq!((bells[0].ticks, bells[0].direction), (49, Direction::North));
        assert!(wobbles.is_empty());
        b.tick_swings(158);
        b.bells(&mut bells);
        assert!(bells.is_empty());
        // Another block there, or the chunk going, ends both.
        let bell = state("minecraft:bell");
        for gone in [true, false] {
            b.bell_event([1, 2, 3], 1, 2);
            b.pot_event([1, 3, 3], 1, 1, 0);
            if gone {
                b.on_block_changed([1, 2, 3], bell, 0);
                b.on_block_changed([1, 3, 3], bell, 0);
            } else {
                b.clear_chunk(0, 0);
            }
            b.bells(&mut bells);
            b.pot_wobbles(&mut wobbles);
            assert!(bells.is_empty() && wobbles.is_empty());
        }
    }

    #[test]
    fn beacons_and_conduits_are_made_with_their_blocks() {
        let (beacon, conduit) = (state("minecraft:beacon"), state("minecraft:conduit"));
        assert!(super::super::made_on_load(beacon) && super::super::made_on_load(conduit));
        let mut b = BlockEntities::default();
        b.on_block_changed([0, 0, 0], 0, beacon);
        b.on_block_changed([5, 0, 0], 0, conduit);
        let (mut conduits, mut beacons) = (Vec::new(), Vec::new());
        b.conduits_and_beacons(&mut conduits, &mut beacons);
        // (A beacon without a beam is not listed.)
        assert_eq!(conduits.len(), 1);
        assert!(beacons.is_empty());
        assert!(b.take_beacon([0, 0, 0]).is_some() && b.take_beacon([5, 0, 0]).is_none());
        let mut c = b.conduit([5, 0, 0]).unwrap();
        c.tick_count = 9;
        b.put_back([5, 0, 0], Data::Conduit(c));
        // (Not where another kind is.)
        b.put_back([0, 0, 0], Data::Conduit(c));
        b.conduits_and_beacons(&mut conduits, &mut beacons);
        assert_eq!(conduits.len(), 1);
        assert_eq!(
            (conduits[0].pos, conduits[0].conduit.tick_count),
            ([5, 0, 0], 9)
        );
        b.on_block_changed([5, 0, 0], conduit, 0);
        b.conduits_and_beacons(&mut conduits, &mut beacons);
        assert!(conduits.is_empty());
    }
}
