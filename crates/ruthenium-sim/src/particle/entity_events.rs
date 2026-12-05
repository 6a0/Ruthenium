//! What an entity does with an entity event (`ClientboundEntityEventPacket`, handed
//! to `Entity.handleEntityEvent` of the entity's class): hearts, smoke, sparkles and
//! the like. Each class answers some events and passes the rest to its superclass;
//! [`EventClass`] says which of the classes that make particles an entity type is.
//!
//! The entity's own generator (`Entity.random`) is the engine's level generator here
//! (see [`super::events`]).

use ruthenium_data::v26_3::registries::{Block, ParticleType};
use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};
use ruthenium_protocol::wire::Reader;

use super::engine::{EntitySpot, FireworkBurst, ParticleEngine};
use super::piece::World;
use crate::shape::Aabb;

/// Which of the classes whose `handleEntityEvent` makes particles an entity type is or
/// extends (from the export's class names).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventClass {
    living: bool,
    mob: bool,
    animal: bool,
    tamable: bool,
    horse: bool,
    ocelot: bool,
    allay: bool,
    dolphin: bool,
    villager: bool,
    witch: bool,
    rabbit: bool,
    fox: bool,
    ravager: bool,
    wolf: bool,
    snowball: bool,
    egg: bool,
    minecart_spawner: bool,
    arrow: bool,
    firework: bool,
    /// `Arrow.ID_EFFECT_COLOR`, of an arrow.
    pub(crate) arrow_colour_field: Option<u8>,
}

impl EventClass {
    pub fn of(d: &EntityTypeData) -> EventClass {
        EventClass::of_classes(|class| d.is(class), d.field("Arrow.ID_EFFECT_COLOR"))
    }

    /// By whether the entity is of each class (its own and those it extends).
    pub(crate) fn of_classes(is: impl Fn(&str) -> bool, arrow_colour_field: Option<u8>) -> Self {
        EventClass {
            living: is("LivingEntity"),
            mob: is("Mob"),
            animal: is("Animal"),
            tamable: is("TamableAnimal"),
            horse: is("AbstractHorse"),
            ocelot: is("Ocelot"),
            allay: is("Allay"),
            dolphin: is("Dolphin"),
            villager: is("Villager"),
            witch: is("Witch"),
            rabbit: is("Rabbit"),
            fox: is("Fox"),
            ravager: is("Ravager"),
            wolf: is("Wolf"),
            snowball: is("Snowball"),
            egg: is("ThrownEgg"),
            minecart_spawner: is("MinecartSpawner"),
            arrow: is("Arrow"),
            firework: is("FireworkRocketEntity"),
            arrow_colour_field,
        }
    }

    /// The local player: a `LivingEntity` as far as particles go.
    pub const PLAYER: EventClass = EventClass {
        living: true,
        mob: false,
        animal: false,
        tamable: false,
        horse: false,
        ocelot: false,
        allay: false,
        dolphin: false,
        villager: false,
        witch: false,
        rabbit: false,
        fox: false,
        ravager: false,
        wolf: false,
        snowball: false,
        egg: false,
        minecart_spawner: false,
        arrow: false,
        firework: false,
        arrow_colour_field: None,
    };

    /// A wolf, which shakes water off (events 8 and 56).
    pub fn is_wolf(&self) -> bool {
        self.wolf
    }
}

/// What an entity event's particles read of the entity.
#[derive(Debug, Clone)]
pub struct EventEntity {
    pub class: EventClass,
    pub spot: EntitySpot,
    /// Where it was as its tick began (`xo`, `yo`, `zo`).
    pub old_position: [f64; 3],
    pub bounding_box: Aabb,
    /// `getYRot` and `getXRot`.
    pub rotation: (f32, f32),
    /// What it holds in its main hand (a fox's mouth), empty for none.
    pub main_hand: ItemStack,
    /// A thrown snowball's or egg's item, empty for none.
    pub item: ItemStack,
    /// An arrow's colour (`Arrow.getColor`), -1 for none.
    pub arrow_colour: i32,
    /// A firework rocket's explosions (`getExplosions`).
    pub fireworks: Vec<FireworkBurst>,
}

/// What an entity event asks of the session besides particles made at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventAfter {
    Nothing,
    /// `Rabbit` (event 1): `spawnSprintParticle`, which reads the block under it.
    Sprint,
    /// `Wolf` (8): it starts shaking water off.
    StartShaking,
    /// `Wolf` (56): it stops.
    StopShaking,
}

/// `EntityEvent`s that make particles (the ones not handled elsewhere).
mod id {
    pub const ARROW_PARTICLES: u8 = 0;
    pub const JUMP: u8 = 1;
    pub const DEATH: u8 = 3;
    pub const TAMING_FAILED: u8 = 6;
    pub const TAMING_SUCCEEDED: u8 = 7;
    pub const SHAKE_WETNESS: u8 = 8;
    pub const LOVE_HEARTS: u8 = 12;
    pub const VILLAGER_ANGRY: u8 = 13;
    pub const VILLAGER_HAPPY: u8 = 14;
    pub const WITCH_HAT_MAGIC: u8 = 15;
    pub const FIREWORKS_EXPLODE: u8 = 17;
    pub const IN_LOVE_HEARTS: u8 = 18;
    pub const SILVERFISH_MERGE_ANIM: u8 = 20;
    pub const DOLPHIN_LOOKING_FOR_TREASURE: u8 = 38;
    pub const TRUSTING_FAILED: u8 = 40;
    pub const TRUSTING_SUCCEEDED: u8 = 41;
    pub const VILLAGER_SWEAT: u8 = 42;
    pub const FOX_EAT: u8 = 45;
    pub const TELEPORT: u8 = 46;
    pub const HONEY_SLIDE: u8 = 53;
    pub const HONEY_JUMP: u8 = 54;
    pub const CANCEL_SHAKE_WETNESS: u8 = 56;
    pub const DROWN_PARTICLES: u8 = 67;
    pub const RAVAGER_ROARED: u8 = 69;
}

/// The event as the entity's classes take it, most derived first: what it does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    None,
    ArrowColour,
    Sprint,
    Thrown,
    /// Seven around it, half a block up (`spawnTamingParticles`, `Animal`'s hearts).
    Around(ParticleType),
    /// `AbstractVillager.addParticlesAroundSelf`: five, a block up.
    Villager(ParticleType),
    Witch,
    Fireworks,
    /// `Allay.spawnHeartParticle`, three times.
    AllayHearts,
    Poof,
    Dolphin,
    FoxEats,
    Teleport,
    Honey(i32),
    Drown,
    Roar,
    StartShaking,
    StopShaking,
}

/// `handleEntityEvent` down the class chain.
fn action(c: &EventClass, event: u8) -> Action {
    use ParticleType as T;
    use id::*;
    // A snowball, an egg and a spawner minecart answer their own events and pass none on.
    if c.snowball || c.egg {
        return if event == DEATH {
            Action::Thrown
        } else {
            Action::None
        };
    }
    if c.minecart_spawner {
        return Action::None;
    }
    let own = if c.arrow {
        (event == ARROW_PARTICLES).then_some(Action::ArrowColour)
    } else if c.firework {
        (event == FIREWORKS_EXPLODE).then_some(Action::Fireworks)
    } else if c.villager {
        match event {
            LOVE_HEARTS => Some(Action::Villager(T::Heart)),
            VILLAGER_ANGRY => Some(Action::Villager(T::AngryVillager)),
            VILLAGER_HAPPY => Some(Action::Villager(T::HappyVillager)),
            VILLAGER_SWEAT => Some(Action::Villager(T::Splash)),
            _ => None,
        }
    } else if c.dolphin {
        (event == DOLPHIN_LOOKING_FOR_TREASURE).then_some(Action::Dolphin)
    } else if c.witch {
        (event == WITCH_HAT_MAGIC).then_some(Action::Witch)
    } else if c.allay {
        (event == IN_LOVE_HEARTS).then_some(Action::AllayHearts)
    } else if c.ravager {
        // (It hands every event on as well; nothing above it makes particles of 69.)
        (event == RAVAGER_ROARED).then_some(Action::Roar)
    } else if c.fox {
        (event == FOX_EAT).then_some(Action::FoxEats)
    } else if c.rabbit {
        (event == JUMP).then_some(Action::Sprint)
    } else if c.ocelot {
        match event {
            TRUSTING_SUCCEEDED => Some(Action::Around(T::Heart)),
            TRUSTING_FAILED => Some(Action::Around(T::Smoke)),
            _ => None,
        }
    } else if c.wolf {
        match event {
            SHAKE_WETNESS => Some(Action::StartShaking),
            CANCEL_SHAKE_WETNESS => Some(Action::StopShaking),
            _ => None,
        }
    } else {
        None
    };
    if let Some(a) = own {
        return a;
    }
    // `TamableAnimal` and `AbstractHorse`.
    if (c.tamable || c.horse) && matches!(event, TAMING_FAILED | TAMING_SUCCEEDED) {
        let kind = if event == TAMING_SUCCEEDED {
            T::Heart
        } else {
            T::Smoke
        };
        return Action::Around(kind);
    }
    if c.animal && event == IN_LOVE_HEARTS {
        return Action::Around(T::Heart);
    }
    if c.mob && event == SILVERFISH_MERGE_ANIM {
        return Action::Poof;
    }
    if c.living {
        match event {
            TELEPORT => return Action::Teleport,
            HONEY_JUMP => return Action::Honey(10),
            DROWN_PARTICLES => return Action::Drown,
            _ => {}
        }
    }
    if event == HONEY_SLIDE {
        return Action::Honey(5);
    }
    Action::None
}

impl ParticleEngine {
    /// An entity event's particles (`handleEntityEvent` of the entity's classes), for
    /// the events made here; what needs the session comes back.
    pub fn entity_event(&mut self, world: &World<'_>, e: &EventEntity, event: u8) -> EventAfter {
        use ParticleType as T;
        let spot = e.spot;
        match action(&e.class, event) {
            Action::None => {}
            Action::Sprint => return EventAfter::Sprint,
            Action::StartShaking => return EventAfter::StartShaking,
            Action::StopShaking => return EventAfter::StopShaking,
            // `Arrow.handleEntityEvent`: twenty of the arrow's colour around it.
            Action::ArrowColour => {
                if e.arrow_colour != -1 {
                    // `ColorParticleOption.create(type, r, g, b)`: the floats back to
                    // 255ths, opaque.
                    let c = [16, 8, 0].map(|shift| {
                        let f = ((e.arrow_colour >> shift) & 0xFF) as f32 / 255.0;
                        mth::floor_f32(f * 255.0) & 0xFF
                    });
                    let particle = Options {
                        kind: T::EntityEffect,
                        data: ParticleData::Colour((0xFF << 24) | c[0] << 16 | c[1] << 8 | c[2]),
                    };
                    for _ in 0..20 {
                        let r = &mut self.level_random;
                        let x = spot.at([(2.0 * r.next_double() - 1.0) * 0.5, 0.0, 0.0])[0];
                        let y = spot.at([0.0, r.next_double(), 0.0])[1];
                        let z = spot.at([0.0, 0.0, (2.0 * r.next_double() - 1.0) * 0.5])[2];
                        self.add(world, &particle, [x, y, z], [0.0; 3]);
                    }
                }
            }
            // `Snowball` and `ThrownEgg` breaking: eight of the item (a snowball's own
            // kind without one), the egg's thrown about.
            Action::Thrown => {
                if e.class.snowball {
                    let particle = if e.item.is_empty() {
                        Options::simple(T::ItemSnowball)
                    } else {
                        item(&e.item)
                    };
                    for _ in 0..8 {
                        self.add(world, &particle, spot.position, [0.0; 3]);
                    }
                } else if !e.item.is_empty() {
                    let particle = item(&e.item);
                    for _ in 0..8 {
                        let r = &mut self.level_random;
                        let v = [0, 1, 2].map(|_| (f64::from(r.next_float()) - 0.5) * 0.08);
                        self.add(world, &particle, spot.position, v);
                    }
                }
            }
            Action::Around(kind) => self.around(world, spot, &Options::simple(kind), 7, 0.02, 0.5),
            Action::Villager(kind) => {
                self.around(world, spot, &Options::simple(kind), 5, 0.02, 1.0);
            }
            Action::Dolphin => {
                let particle = Options::simple(T::HappyVillager);
                self.around(world, spot, &particle, 7, 0.01, 0.2);
            }
            Action::AllayHearts => {
                self.around(world, spot, &Options::simple(T::Heart), 3, 0.02, 0.5);
            }
            // `Witch.handleEntityEvent`: magic over its hat, ten to forty-four (the
            // bound is drawn again before each).
            Action::Witch => {
                let particle = Options::simple(T::Witch);
                let spread = f64::from(0.13_f32);
                let mut i = 0;
                while i < self.level_random.next_int(35) + 10 {
                    let r = &mut self.level_random;
                    let x = spot.position[0] + r.next_gaussian() * spread;
                    let y = e.bounding_box.max[1] + 0.5 + r.next_gaussian() * spread;
                    let z = spot.position[2] + r.next_gaussian() * spread;
                    self.add(world, &particle, [x, y, z], [0.0; 3]);
                    i += 1;
                }
            }
            Action::Fireworks => self.fireworks(world, spot.position, spot.delta, &e.fireworks),
            // `Mob.spawnAnim`: `makePoofParticles`.
            Action::Poof => self.death_poof(world, spot),
            // `Fox.handleEntityEvent`: pieces of what is in its mouth.
            Action::FoxEats => {
                if !e.main_hand.is_empty() {
                    let particle = item(&e.main_hand);
                    let (y_rot, x_rot) = e.rotation;
                    let look = view_vector(x_rot, y_rot);
                    for _ in 0..8 {
                        let r = &mut self.level_random;
                        let d = [
                            (f64::from(r.next_float()) - 0.5) * 0.1,
                            f64::from(r.next_float()) * 0.1 + 0.1,
                            0.0,
                        ];
                        let d = super::sources::y_rotated(
                            super::sources::x_rotated(d, -x_rot * 0.017_453_292),
                            -y_rot * 0.017_453_292,
                        );
                        let at = [
                            spot.position[0] + look[0] / 2.0,
                            spot.position[1],
                            spot.position[2] + look[2] / 2.0,
                        ];
                        self.add(world, &particle, at, [d[0], d[1] + 0.05, d[2]]);
                    }
                }
            }
            // `LivingEntity.handleEntityEvent` 46: a teleport (a chorus fruit, an
            // enderman): portal particles along the way from where its tick began.
            Action::Teleport => {
                let particle = Options::simple(T::Portal);
                let (old, now) = (e.old_position, spot.position);
                let (width, height) = (f64::from(spot.width), f64::from(spot.height));
                for i in 0..128 {
                    let d = f64::from(i) / 127.0;
                    let r = &mut self.level_random;
                    let v = [0, 1, 2].map(|_| f64::from((r.next_float() - 0.5) * 0.2));
                    let x =
                        mth::lerp_f64(d, old[0], now[0]) + (r.next_double() - 0.5) * width * 2.0;
                    let y = mth::lerp_f64(d, old[1], now[1]) + r.next_double() * height;
                    let z =
                        mth::lerp_f64(d, old[2], now[2]) + (r.next_double() - 0.5) * width * 2.0;
                    self.add(world, &particle, [x, y, z], v);
                }
            }
            // `HoneyBlock.showParticles`: pieces of a honey block where it is.
            Action::Honey(count) => {
                let particle = Options {
                    kind: T::Block,
                    data: ParticleData::Block(Block::HoneyBlock.default_state().id() as i32),
                };
                for _ in 0..count {
                    self.add(world, &particle, spot.position, [0.0; 3]);
                }
            }
            // `LivingEntity.makeDrownParticles`: bubbles moving with it.
            Action::Drown => {
                let particle = Options::simple(T::Bubble);
                for _ in 0..8 {
                    let r = &mut self.level_random;
                    // `triangle(0, 1)`.
                    let o = [0, 1, 2].map(|_| 0.0 + 1.0 * (r.next_double() - r.next_double()));
                    let at = [0, 1, 2].map(|i| spot.position[i] + o[i]);
                    self.add(world, &particle, at, spot.delta);
                }
            }
            // `Ravager.addRoarParticleEffects`: poofs out of its middle.
            Action::Roar => {
                let b = &e.bounding_box;
                let centre = [0, 1, 2].map(|i| mth::lerp_f64(0.5, b.min[i], b.max[i]));
                let particle = Options::simple(T::Poof);
                for _ in 0..40 {
                    let r = &mut self.level_random;
                    let v = [0, 1, 2].map(|_| r.next_gaussian() * 0.2);
                    self.add(world, &particle, centre, v);
                }
            }
        }
        EventAfter::Nothing
    }

    /// `count` particles drifting from random places in and around the entity's box,
    /// `up` blocks higher, at bell-curve speeds of `speed` (`spawnTamingParticles`,
    /// `addParticlesAroundSelf` and their like).
    fn around(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        particle: &Options,
        count: u32,
        speed: f64,
        up: f64,
    ) {
        for _ in 0..count {
            let r = &mut self.level_random;
            let v = [0, 1, 2].map(|_| r.next_gaussian() * speed);
            // `getRandomX(1)`, `getRandomY() + up`, `getRandomZ(1)`.
            let x = spot.at([2.0 * r.next_double() - 1.0, 0.0, 0.0])[0];
            let y = spot.at([0.0, r.next_double(), 0.0])[1] + up;
            let z = spot.at([0.0, 0.0, 2.0 * r.next_double() - 1.0])[2];
            self.add(world, particle, [x, y, z], v);
        }
    }

    /// `ClientLevel.createFireworks`: a rocket without explosions puffs two to four
    /// poofs; one with them starts its show.
    pub fn fireworks(
        &mut self,
        world: &World<'_>,
        pos: [f64; 3],
        vel: [f64; 3],
        bursts: &[FireworkBurst],
    ) {
        if bursts.is_empty() {
            let mut i = 0;
            while i < self.level_random.next_int(3) + 2 {
                let r = &mut self.level_random;
                let vx = r.next_gaussian() * 0.05;
                let vz = r.next_gaussian() * 0.05;
                self.add(
                    world,
                    &Options::simple(ParticleType::Poof),
                    pos,
                    [vx, 0.005, vz],
                );
                i += 1;
            }
        } else {
            self.create_fireworks(world, pos, vel, bursts);
        }
    }

    /// One tick of a wolf shaking water off (`Wolf.tick`, the client's side): its
    /// shake goes on (`shake`: `shakeAnim`), and past four tenths of it the drops
    /// fly. False once it is done. `wet`: it is in water or rain, which holds the shake
    /// still (the server stops it).
    pub fn wolf_shake(
        &mut self,
        world: &World<'_>,
        spot: EntitySpot,
        shake: &mut f32,
        wet: bool,
    ) -> bool {
        if wet {
            return true;
        }
        if *shake == 0.0 {
            // The shake's sound: its pitch.
            self.level_random.next_float();
            self.level_random.next_float();
        }
        let before = *shake;
        *shake += 0.05;
        if before >= 2.0 {
            *shake = 0.0;
            return false;
        }
        if *shake > 0.4 {
            let yt = spot.position[1] as f32;
            let count = (mth::sin(f64::from((*shake - 0.4) * std::f32::consts::PI)) * 7.0) as i32;
            for _ in 0..count {
                let r = &mut self.level_random;
                let xo = (r.next_float() * 2.0 - 1.0) * spot.width * 0.5;
                let zo = (r.next_float() * 2.0 - 1.0) * spot.width * 0.5;
                let at = [
                    spot.position[0] + f64::from(xo),
                    f64::from(yt + 0.8),
                    spot.position[2] + f64::from(zo),
                ];
                self.add(
                    world,
                    &Options::simple(ParticleType::Splash),
                    at,
                    spot.delta,
                );
            }
        }
        true
    }
}

fn item(stack: &ItemStack) -> Options {
    Options {
        kind: ParticleType::Item,
        data: ParticleData::Item(Box::new(stack.clone())),
    }
}

/// `Entity.calculateViewVector`: where it looks, by the sine table.
fn view_vector(x_rot: f32, y_rot: f32) -> [f64; 3] {
    let x = x_rot * 0.017_453_292;
    let y = -y_rot * 0.017_453_292;
    let (y_cos, y_sin) = (mth::cos(f64::from(y)), mth::sin(f64::from(y)));
    let (x_cos, x_sin) = (mth::cos(f64::from(x)), mth::sin(f64::from(x)));
    [
        f64::from(y_sin * x_cos),
        f64::from(-x_sin),
        f64::from(y_cos * x_cos),
    ]
}

/// A rocket's explosions as its item's `fireworks` component carries them (as the
/// server sent them): none without one or if it can't be read.
pub fn firework_bursts(patch: &ruthenium_protocol::item::ComponentPatch) -> Vec<FireworkBurst> {
    let Some(ruthenium_protocol::item::Component::Other { data, .. }) =
        patch.get(ruthenium_data::v26_3::registries::DataComponentType::Fireworks)
    else {
        return Vec::new();
    };
    read_bursts(data).unwrap_or_default()
}

/// `Fireworks.STREAM_CODEC`: the flight's length, then up to 256 explosions, each
/// its shape, colours, fading colours, trail and twinkle.
pub(crate) fn read_bursts(data: &[u8]) -> Option<Vec<FireworkBurst>> {
    let mut r = Reader::new(data);
    r.varint().ok()?;
    let count = r.varint().ok()?;
    if !(0..=256).contains(&count) {
        return None;
    }
    let mut bursts = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let shape = r.varint().ok()?;
        let mut colours = || -> Option<Vec<i32>> {
            let n = r.varint().ok()?;
            // Four bytes each: no more than there are.
            if n < 0 || n as usize > r.remaining() / 4 {
                return None;
            }
            (0..n).map(|_| r.i32().ok()).collect()
        };
        let colours_read = colours()?;
        let fade = colours()?;
        let trail = r.bool().ok()?;
        let twinkle = r.bool().ok()?;
        bursts.push(FireworkBurst {
            shape,
            colours: colours_read,
            fade_colours: fade,
            trail,
            twinkle,
        });
    }
    Some(bursts)
}
