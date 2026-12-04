//! How far the view widens and narrows with the player's speed, flight and items
//! (`AbstractClientPlayer.getFieldOfViewModifier`), eased tick by tick as the camera does
//! (`Camera.tickFov`).
//!
//! The camera ticks before the entities (`GameRenderer.tick` comes before
//! `level.tickEntities` in `Minecraft.tick`), so a tick's target is taken from the player
//! as the last tick and this tick's key binds left it. The FOV Effects option scales the
//! target, not the eased value, and a spyglass in first person ignores it.
//!
//! Ruthenium's FOV Changer module scales each cause on its own ([`modifier_by_cause`]);
//! without it the target is vanilla's to the bit ([`modifier`]).

use ruthenium_javamath::mth;

use crate::player::LocalPlayer;

/// What the field of view's modifier reads from the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FovInputs {
    /// Flying (`getAbilities().flying`).
    pub flying: bool,
    /// The walking speed the server gave (`getAbilities().getWalkingSpeed()`).
    pub walking_speed: f32,
    /// The movement speed attribute's value, sprinting and effects included.
    pub movement_speed: f64,
    /// The same without the sprint's modifier (effects and the rest included).
    pub unsprinted_speed: f64,
    /// Ticks spent drawing a bow, while one is drawn.
    pub bow_ticks: Option<i32>,
    /// Looking through a spyglass (`isScoping`).
    pub scoping: bool,
}

impl FovInputs {
    /// The player's, as of now.
    pub fn of(p: &LocalPlayer) -> FovInputs {
        let using = p.is_using_item();
        let item = p.use_item();
        FovInputs {
            flying: p.abilities.flying,
            walking_speed: p.abilities.walking_speed,
            movement_speed: p.attributes.movement_speed.value(),
            unsprinted_speed: p
                .attributes
                .movement_speed
                .value_without(crate::player::SPRINTING),
            // `getTicksUsingItem`: the use's duration less the ticks left.
            bow_ticks: (using && item.c.name == "minecraft:bow")
                .then(|| item.c.use_duration - p.use_remaining()),
            scoping: p.is_scoping(),
        }
    }
}

/// `getFieldOfViewModifier(firstPerson, effectScale)`: the factor the field of view eases
/// towards.
pub fn modifier(i: &FovInputs, first_person: bool, effect_scale: f32) -> f32 {
    let mut modifier = 1.0f32;
    if i.flying {
        modifier *= 1.1;
    }
    if i.walking_speed != 0.0 {
        let speed_factor = i.movement_speed as f32 / i.walking_speed;
        modifier *= (speed_factor + 1.0) / 2.0;
    }
    if let Some(ticks) = i.bow_ticks {
        let scale = (ticks as f32 / 20.0).min(1.0);
        modifier *= 1.0 - scale * scale * 0.15;
    } else if first_person && i.scoping {
        return 0.1;
    }
    mth::lerp(effect_scale, 1.0, modifier)
}

/// How much of each cause of a change in the field of view is kept, 0 (none of it) to 1
/// (all of it, as vanilla has it): the FOV Changer module's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FovCauses {
    pub flying: f32,
    /// The sprint's own share of the speed's.
    pub sprint: f32,
    /// The rest of the speed's: Speed, Slowness and whatever else changes the movement
    /// speed attribute.
    pub speed: f32,
    /// Drawing a bow.
    pub bow: f32,
    /// Looking through a spyglass in first person.
    pub spyglass: f32,
}

impl FovCauses {
    /// Every cause as vanilla has it.
    pub const ALL: FovCauses = FovCauses {
        flying: 1.0,
        sprint: 1.0,
        speed: 1.0,
        bow: 1.0,
        spyglass: 1.0,
    };
}

/// [`modifier`] with each cause kept as `causes` says: each factor of vanilla's product
/// eased towards 1 on its own, by the FOV Effects option times its cause's share (so the
/// option, an accessibility setting, still turns all of them off). The speed's factor
/// `(speed / walking + 1) / 2` is split into the one without the sprint and what the
/// sprint multiplies it by. A spyglass, which vanilla leaves out of the option, is eased
/// from 1 to its 0.1 by its own share alone. With every cause whole this is vanilla's
/// target up to the floats' rounding (the factors are eased one by one, not their
/// product); the session uses [`modifier`] itself while the module is off.
pub fn modifier_by_cause(
    i: &FovInputs,
    first_person: bool,
    effect_scale: f32,
    causes: &FovCauses,
) -> f32 {
    let part = |share: f32, factor: f32| mth::lerp(effect_scale * share, 1.0, factor);
    let mut modifier = 1.0f32;
    if i.flying {
        modifier *= part(causes.flying, 1.1);
    }
    if i.walking_speed != 0.0 {
        let walking = (i.unsprinted_speed as f32 / i.walking_speed + 1.0) / 2.0;
        let full = (i.movement_speed as f32 / i.walking_speed + 1.0) / 2.0;
        let sprint = if walking != 0.0 { full / walking } else { 1.0 };
        modifier *= part(causes.speed, walking) * part(causes.sprint, sprint);
    }
    if let Some(ticks) = i.bow_ticks {
        let scale = (ticks as f32 / 20.0).min(1.0);
        modifier *= part(causes.bow, 1.0 - scale * scale * 0.15);
    } else if first_person && i.scoping {
        // (Whole, exactly vanilla's.)
        return if causes.spyglass >= 1.0 {
            0.1
        } else {
            mth::lerp(causes.spyglass, 1.0, 0.1)
        };
    }
    modifier
}

/// The camera's eased modifier (`fovModifier` and `oldFovModifier`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FovEase {
    pub old: f32,
    pub now: f32,
}

impl Default for FovEase {
    /// Vanilla's camera starts at 0 when the game starts and keeps its value from one
    /// world to the next; the level's loading screen hides either. A session starts at
    /// rest instead, so that no frame can be drawn with a field of view of nothing.
    fn default() -> FovEase {
        FovEase { old: 1.0, now: 1.0 }
    }
}

impl FovEase {
    /// The least and the most the eased modifier may be.
    pub const MIN: f32 = 0.1;
    pub const MAX: f32 = 1.5;

    /// One tick: half the way to `target`, clamped.
    pub fn tick(&mut self, target: f32) {
        self.old = self.now;
        let eased = self.now + (target - self.now) * 0.5;
        self.now = eased.clamp(Self::MIN, Self::MAX);
    }

    /// The modifier `partial_tick` of the way through the tick.
    pub fn at(&self, partial_tick: f32) -> f32 {
        mth::lerp(partial_tick, self.old, self.now)
    }

    /// The field of view drawn with the FOV option's `degrees` (`Camera.calculateFov`,
    /// before the narrowing in fluids).
    pub fn field_of_view(&self, degrees: f32, partial_tick: f32) -> f32 {
        degrees * self.at(partial_tick)
    }
}

/// The camera's eye height (`Camera.eyeHeight` and `eyeHeightOld`): each tick, before
/// the entities tick, it goes half the way to the camera entity's eye height, and it is
/// drawn between the two by the partial tick. Sneaking, crawling, swimming or lying down
/// lowers the view smoothly over a few ticks, while the entity's own eye height (which
/// the crosshair's pick and movement read) changes at once.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EyeEase {
    pub old: f32,
    pub now: f32,
    /// Ticked at least once. Vanilla's camera starts at 0 when the game starts, under the
    /// level's loading screen; a session starts at rest at the entity's eye height.
    started: bool,
}

impl EyeEase {
    /// `Camera.tick`: half the way to the entity's `eye_height`.
    pub fn tick(&mut self, eye_height: f32) {
        if !self.started {
            *self = EyeEase {
                old: eye_height,
                now: eye_height,
                started: true,
            };
            return;
        }
        self.old = self.now;
        self.now += (eye_height - self.now) * 0.5;
    }

    /// The eye height drawn `partial_tick` of the way through the tick (`alignWithEntity`),
    /// once a tick has set it.
    pub fn at(&self, partial_tick: f32) -> Option<f32> {
        self.started
            .then(|| mth::lerp(partial_tick, self.old, self.now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Standing up from a sneak: 1.27 to 1.62, half the way each tick, drawn between.
    #[test]
    fn the_camera_eases_to_the_eye_height() {
        let mut e = EyeEase::default();
        assert_eq!(e.at(0.5), None);
        e.tick(1.27);
        assert_eq!((e.old, e.now, e.at(0.3)), (1.27, 1.27, Some(1.27)));
        e.tick(1.62);
        assert_eq!((e.old, e.now), (1.27, 1.27 + (1.62 - 1.27) * 0.5));
        let mid = e.at(0.5).unwrap();
        assert_eq!(mid, 1.27 + 0.5 * (e.now - 1.27));
        e.tick(1.62);
        assert_eq!(e.now, e.old + (1.62 - e.old) * 0.5);
        for _ in 0..40 {
            e.tick(1.62);
        }
        assert!((e.now - 1.62).abs() < 1e-6);
    }

    fn walking() -> FovInputs {
        FovInputs {
            flying: false,
            walking_speed: 0.1,
            movement_speed: 0.10000000149011612,
            unsprinted_speed: 0.10000000149011612,
            bow_ticks: None,
            scoping: false,
        }
    }

    #[test]
    fn walking_is_one_and_sprinting_widens() {
        assert_eq!(modifier(&walking(), true, 1.0), 1.0);
        // The sprint modifier: +30% of the base, multiplied in.
        let sprint = FovInputs {
            movement_speed: 0.10000000149011612 * 1.3,
            ..walking()
        };
        let m = modifier(&sprint, true, 1.0);
        assert_eq!(
            m,
            (((0.10000000149011612f64 * 1.3) as f32 / 0.1) + 1.0) / 2.0
        );
        assert!((m - 1.15).abs() < 1e-6);
        // Half the option: half the change; none at 0.
        assert_eq!(modifier(&sprint, true, 0.5), 1.0 + 0.5 * (m - 1.0));
        assert_eq!(modifier(&sprint, true, 0.0), 1.0);
    }

    #[test]
    fn flying_and_a_zero_walking_speed() {
        let flying = FovInputs {
            flying: true,
            ..walking()
        };
        assert_eq!(modifier(&flying, true, 1.0), 1.1);
        let still = FovInputs {
            walking_speed: 0.0,
            ..walking()
        };
        assert_eq!(modifier(&still, true, 1.0), 1.0);
    }

    #[test]
    fn a_bow_narrows_over_twenty_ticks() {
        let bow = |t| FovInputs {
            bow_ticks: Some(t),
            ..walking()
        };
        assert_eq!(modifier(&bow(0), true, 1.0), 1.0);
        assert_eq!(modifier(&bow(10), true, 1.0), 1.0 - 0.25 * 0.15);
        assert_eq!(modifier(&bow(20), true, 1.0), 0.85);
        assert_eq!(modifier(&bow(60), true, 1.0), 0.85);
    }

    #[test]
    fn a_spyglass_ignores_the_option_in_first_person_only() {
        let scoping = FovInputs {
            scoping: true,
            ..walking()
        };
        assert_eq!(modifier(&scoping, true, 0.0), 0.1);
        assert_eq!(modifier(&scoping, false, 1.0), 1.0);
    }

    /// Sprinting with Speed II (+40% of the base, then the sprint's +30% of the total),
    /// flying, a bow drawn half way.
    fn everything() -> FovInputs {
        let base = 0.10000000149011612f64;
        let unsprinted = base * (1.0 + 0.4);
        FovInputs {
            flying: true,
            movement_speed: unsprinted * (1.0 + 0.30000001192092896),
            unsprinted_speed: unsprinted,
            bow_ticks: Some(10),
            ..walking()
        }
    }

    #[test]
    fn each_cause_is_kept_as_its_share_says() {
        let i = everything();
        // Whole, every cause is vanilla's (to the floats' rounding).
        let vanilla = modifier(&i, true, 1.0);
        let whole = modifier_by_cause(&i, true, 1.0, &FovCauses::ALL);
        assert!((whole - vanilla).abs() < 1e-6, "{whole} {vanilla}");
        // None of any: nothing changes the view.
        let none = FovCauses {
            flying: 0.0,
            sprint: 0.0,
            speed: 0.0,
            bow: 0.0,
            spyglass: 0.0,
        };
        assert_eq!(modifier_by_cause(&i, true, 1.0, &none), 1.0);
        // One cause at a time: its own factor, the others gone.
        let only = |c: FovCauses| modifier_by_cause(&i, true, 1.0, &c);
        let walking = (1.4f64 * 0.10000000149011612) as f32 / 0.1;
        let walking = (walking + 1.0) / 2.0;
        assert_eq!(
            only(FovCauses {
                flying: 1.0,
                ..none
            }),
            1.1
        );
        assert_eq!(only(FovCauses { speed: 1.0, ..none }), walking);
        let sprint = only(FovCauses {
            sprint: 1.0,
            ..none
        });
        assert!((sprint * walking - vanilla / 1.1 / (1.0 - 0.25 * 0.15)).abs() < 1e-6);
        assert_eq!(only(FovCauses { bow: 1.0, ..none }), 1.0 - 0.25 * 0.15);
        // Half the sprint: half its change, the rest whole.
        let half = FovCauses {
            sprint: 0.5,
            ..FovCauses::ALL
        };
        let expect = 1.1 * walking * (1.0 + 0.5 * (sprint - 1.0)) * (1.0 - 0.25 * 0.15);
        assert!((modifier_by_cause(&i, true, 1.0, &half) - expect).abs() < 1e-6);
        // The FOV Effects option still scales them all, down to nothing.
        assert_eq!(modifier_by_cause(&i, true, 0.0, &FovCauses::ALL), 1.0);
        let quarter = modifier_by_cause(&i, true, 0.25, &FovCauses::ALL);
        assert!(quarter > 1.0 && quarter < whole);
    }

    #[test]
    fn the_spyglass_has_a_share_of_its_own() {
        let scoping = FovInputs {
            scoping: true,
            ..everything()
        };
        let scoping = FovInputs {
            bow_ticks: None,
            ..scoping
        };
        // Whole: vanilla's 0.1, whatever the option says; none: no narrowing at all.
        assert_eq!(modifier_by_cause(&scoping, true, 0.0, &FovCauses::ALL), 0.1);
        let none = FovCauses {
            spyglass: 0.0,
            ..FovCauses::ALL
        };
        assert_eq!(modifier_by_cause(&scoping, true, 1.0, &none), 1.0);
        let half = FovCauses {
            spyglass: 0.5,
            ..FovCauses::ALL
        };
        assert!((modifier_by_cause(&scoping, true, 1.0, &half) - 0.55).abs() < 1e-6);
        // Not in third person.
        assert!(modifier_by_cause(&scoping, false, 1.0, &FovCauses::ALL) > 1.0);
    }

    #[test]
    fn the_ease_goes_half_way_and_is_clamped() {
        let mut e = FovEase::default();
        e.tick(1.15);
        assert_eq!((e.old, e.now), (1.0, 1.075));
        assert_eq!(e.at(0.5), 1.0375);
        e.tick(3.0);
        assert_eq!(e.now, 1.5);
        let mut low = FovEase::default();
        low.tick(-1.0);
        assert_eq!(low.now, 0.1);
        // Drawn at the option's degrees times the modifier between the ticks.
        assert_eq!(e.field_of_view(70.0, 0.0), 70.0 * 1.075);
        assert_eq!(e.field_of_view(90.0, 1.0), 90.0 * 1.5);
    }
}
