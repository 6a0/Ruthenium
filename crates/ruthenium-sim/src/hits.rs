//! The player's own hits that the server took, and the player being hurt, as the
//! server's damage events tell them (`ClientboundDamageEventPacket`): what the Combo
//! Counter and the Hit Indicator show. Nothing here is guessed from the player's own
//! clicks: an attack the server did not take (out of reach, a shield, the target's
//! invulnerable ticks) sends no damage event, so it is no hit.
//!
//! The server sends a damage event when an entity takes a hit in full
//! (`LivingEntity.hurtServer`, LivingEntity.java:1242): not for a hit a shield blocked
//! (`onBlocked` instead), not for a weaker or equal hit within its invulnerable ticks
//! (`damageCooldownTime > 10`, LivingEntity.java:1219), not for one that did nothing
//! (a player's 0 damage, Player.java:701, an invulnerable or creative target, a dead
//! one). A stronger hit within those ticks hurts by the difference without an event: it
//! is not counted. Every player tracking the entity gets the event, the attacker among
//! them (`ServerLevel.broadcastDamageEvent`, ServerLevel.java:1204).

/// How long, in client ticks, a combo waits for its next melee hit: the Combo Counter's
/// choices (1, 2, 3, 5 and 10 seconds).
pub const COMBO_TIMEOUTS: [i32; 5] = [20, 40, 60, 100, 200];

/// One of the player's own hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Landed {
    /// The HUD's tick it came at (`HudState::ticks`).
    pub tick: i32,
    /// The entity hit.
    pub target: i32,
    /// The server said right after that the target died of it: its death (entity event
    /// 3, `LivingEntity.die`, LivingEntity.java:1483) came within a tick, with no other
    /// damage to it between.
    pub killed: bool,
}

/// The player's own hits and hurts; see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HitLog {
    /// The last hit of the player's own doing: its attack, a projectile it shot, an
    /// explosion it set off.
    pub last: Option<Landed>,
    /// The last of its own attacks (the player dealt the damage itself).
    pub last_melee: Option<Landed>,
    /// The tick the player was last hurt at.
    pub last_hurt: Option<i32>,
    /// Melee hits in a row since the player was last hurt, none further apart than each
    /// of [`COMBO_TIMEOUTS`].
    combos: [u32; COMBO_TIMEOUTS.len()],
    /// The entity the last damage to which was the player's, and when.
    credited: Option<(i32, i32)>,
}

impl HitLog {
    /// A damage event on `entity`, caused by `cause` and dealt by `direct` (-1:
    /// none), `own` being the player's entity id and `tick` the HUD's tick. `thorns`: the
    /// damage is the `minecraft:thorns` kind (what the player's armour does to its
    /// attacker is no hit of the player's).
    pub fn damage_event(
        &mut self,
        own: i32,
        tick: i32,
        entity: i32,
        cause: i32,
        direct: i32,
        thorns: bool,
    ) {
        if entity == own {
            self.hurt(tick);
            return;
        }
        if cause != own || thorns {
            // Someone else's damage: the target's death is no longer certainly the
            // player's doing.
            if self.credited.is_some_and(|(e, _)| e == entity) {
                self.credited = None;
            }
            return;
        }
        let landed = Landed {
            tick,
            target: entity,
            killed: false,
        };
        self.last = Some(landed);
        self.credited = Some((entity, tick));
        if direct != own {
            return;
        }
        let since = self.last_melee.map(|l| tick.wrapping_sub(l.tick));
        for (combo, timeout) in self.combos.iter_mut().zip(COMBO_TIMEOUTS) {
            *combo = match since {
                Some(s) if s <= timeout && *combo > 0 => combo.saturating_add(1),
                _ => 1,
            };
        }
        self.last_melee = Some(landed);
    }

    /// The player was hurt: a damage event on it, or its health set lower.
    pub fn hurt(&mut self, tick: i32) {
        self.last_hurt = Some(tick);
        self.combos = [0; COMBO_TIMEOUTS.len()];
    }

    /// `entity` died (entity event 3): a kill, if the player's hit on it was the last
    /// damage it took, a tick ago at most.
    pub fn died(&mut self, entity: i32, tick: i32) {
        let Some((target, at)) = self.credited else {
            return;
        };
        if target != entity || !(0..=1).contains(&tick.wrapping_sub(at)) {
            return;
        }
        self.credited = None;
        for landed in [&mut self.last, &mut self.last_melee].into_iter().flatten() {
            if (landed.target, landed.tick) == (target, at) {
                landed.killed = true;
            }
        }
    }

    /// The melee hits in a row at `now`, the hits being no further apart than
    /// [`COMBO_TIMEOUTS`]`[timeout]` and the last no longer ago: 0 once that has passed,
    /// or since the player was hurt.
    pub fn combo(&self, timeout: usize, now: i32) -> u32 {
        let Some(&limit) = COMBO_TIMEOUTS.get(timeout) else {
            return 0;
        };
        match self.last_melee {
            Some(l) if now.wrapping_sub(l.tick) <= limit => self.combos[timeout],
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: i32 = 10;
    const ZOMBIE: i32 = 20;
    const OTHER: i32 = 30;
    const ARROW: i32 = 40;

    /// The player's attack on `target` at `tick`.
    fn hit(log: &mut HitLog, target: i32, tick: i32) {
        log.damage_event(ME, tick, target, ME, ME, false);
    }

    #[test]
    fn melee_hits_count_up_until_the_player_is_hurt_or_waits_too_long() {
        let mut log = HitLog::default();
        assert_eq!(log.combo(1, 0), 0);
        for (n, tick) in [100, 112, 124].into_iter().enumerate() {
            hit(&mut log, ZOMBIE, tick);
            assert_eq!(log.combo(1, tick), n as u32 + 1);
        }
        // Another target goes on with the combo.
        hit(&mut log, OTHER, 140);
        assert_eq!(log.combo(1, 140), 4);
        // Two seconds after the last hit it still stands; a tick later it is gone.
        assert_eq!(log.combo(1, 180), 4);
        assert_eq!(log.combo(1, 181), 0);
        // With a 1 s timeout the gap of 16 ticks kept it, a longer one would not.
        assert_eq!(log.combo(0, 140), 4);
        hit(&mut log, ZOMBIE, 165);
        assert_eq!((log.combo(0, 165), log.combo(1, 165)), (1, 5));
        // After the timeout, the next hit starts again at one.
        hit(&mut log, ZOMBIE, 300);
        assert_eq!((log.combo(1, 300), log.combo(4, 300)), (1, 6));
        // The player is hurt (a damage event on it, whoever caused it): back to 0, and
        // the next hit is the first.
        log.damage_event(ME, 305, ME, OTHER, OTHER, false);
        assert_eq!((log.combo(1, 305), log.combo(4, 305)), (0, 0));
        assert_eq!(log.last_hurt, Some(305));
        hit(&mut log, ZOMBIE, 310);
        assert_eq!(log.combo(4, 310), 1);
        log.hurt(311);
        assert_eq!(log.combo(4, 311), 0);
        // A timeout that is none counts nothing.
        assert_eq!(log.combo(COMBO_TIMEOUTS.len(), 311), 0);
    }

    #[test]
    fn only_the_players_own_damage_is_a_hit_and_only_its_attacks_are_melee() {
        let mut log = HitLog::default();
        // Someone else's hit, and damage with no cause (fire, a fall).
        log.damage_event(ME, 1, ZOMBIE, OTHER, OTHER, false);
        log.damage_event(ME, 2, ZOMBIE, -1, -1, false);
        assert_eq!(log, HitLog::default());
        // The player's thorns hurting whoever hit it.
        log.damage_event(ME, 3, OTHER, ME, ME, true);
        assert_eq!(log.last, None);
        // An arrow it shot: a hit, not melee, no combo.
        log.damage_event(ME, 4, ZOMBIE, ME, ARROW, false);
        let arrow = Landed {
            tick: 4,
            target: ZOMBIE,
            killed: false,
        };
        assert_eq!((log.last, log.last_melee), (Some(arrow), None));
        assert_eq!(log.combo(4, 4), 0);
        hit(&mut log, OTHER, 6);
        assert_eq!(log.last.map(|l| l.target), Some(OTHER));
        assert_eq!(log.last_melee, log.last);
        assert_eq!(log.combo(4, 6), 1);
    }

    #[test]
    fn a_death_right_after_the_players_hit_is_its_kill() {
        let mut log = HitLog::default();
        hit(&mut log, ZOMBIE, 50);
        // Another entity's death is not.
        log.died(OTHER, 50);
        assert!(!log.last.unwrap().killed);
        log.died(ZOMBIE, 51);
        assert!(log.last.unwrap().killed && log.last_melee.unwrap().killed);
        // Too late to be certain.
        hit(&mut log, OTHER, 60);
        log.died(OTHER, 62);
        assert!(!log.last.unwrap().killed);
        // Someone else hurt it after the player did.
        hit(&mut log, ZOMBIE, 70);
        log.damage_event(ME, 70, ZOMBIE, OTHER, OTHER, false);
        log.died(ZOMBIE, 70);
        assert!(!log.last.unwrap().killed);
        // A kill by an arrow marks the last hit, not the last melee one.
        log.damage_event(ME, 80, OTHER, ME, ARROW, false);
        log.died(OTHER, 80);
        assert!(log.last.unwrap().killed);
        assert_eq!(
            log.last_melee.map(|l| (l.tick, l.killed)),
            Some((70, false))
        );
    }
}
