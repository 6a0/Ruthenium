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
//! one). Every player tracking the entity gets the event, the attacker among them
//! (`ServerLevel.broadcastDamageEvent`, ServerLevel.java:1204).
//!
//! A stronger hit within those ticks hurts by the difference without a damage event,
//! but the attack was taken (`hurtOrSimulate` is true), so the server plays the
//! attack's sound where the attacker stands, to it too: a critical hit's, a sweep's, or
//! a strong or weak one's (`Player.attack`, `attackVisualEffects`, `doSweepAttack`,
//! Player.java:974-983, 1045-1058, 1145). Such a sound where the player stands, with no
//! damage event of its own just before, soon after one of its melee hits and with no
//! hurt since, is counted as a hit on the same target ([`HitLog::attack_sound`]).
//!
//! Only the player's own attacks on that target may count so. Every player near gets
//! the sound (`playSound(null, ...)`), and the attack it answers may have been on a boat,
//! an armour stand or another mob, which sends no damage event either (only
//! `LivingEntity` broadcasts one). So the client keeps the attacks it sent
//! (`ServerboundAttackPacket`, `MultiPlayerGameMode.attack`) until a sound answers each:
//! the server plays exactly one of [`ATTACK_SOUNDS`] or [`NO_DAMAGE_SOUND`] for each
//! attack it runs, in the order they came (`Player.attack`, Player.java:940-993; the
//! knockback sound comes besides and is not one of them). A sound counts only when every
//! attack still waiting was on one entity, and one the last melee attack hurt (the one
//! attacked, or a sweep's other): whichever attack it answers, it was on that entity. The server ignores some attacks without a sound (out
//! of its reach, `cannotAttack`): one of those waits on, and while it does, a sound can't
//! be told apart from it unless it was on the same target. After [`ATTACK_ANSWER`] it is
//! given up on (a sound for it later than that comes after a stalled connection, in a
//! burst with the damage events, never 2 ticks after one). With one too many waiting the
//! oldest is given up on while its sound may still come, so the log is unsure: nothing
//! counts until no attack waits. Where the client can't be sure, the hit is not counted:
//! the counter may miss a stronger hit, never count one too many.
//! Which sounds are the player's own (where it stands, nearer it than any other player)
//! is the session's part.
//!
//! The Combo Counter counts attacks, not targets: a sweep's other targets, hurt in the
//! same tick as the one attacked, add nothing (the PvP clients' combo counters count
//! the hits the player made, and the server took one attack).

/// How long, in client ticks, a combo waits for its next melee hit: the Combo Counter's
/// choices (1, 2, 3, 5 and 10 seconds).
pub const COMBO_TIMEOUTS: [i32; 5] = [20, 40, 60, 100, 200];

/// Ticks after a hit taken in full in which a stronger one is taken in part
/// (`damageCooldownTime > 10`, from 20, LivingEntity.java:1219; a tick more for the
/// client's and the server's ticks not lining up).
pub const STRONGER_WINDOW: i32 = 10;

/// How long, in client ticks, an attack sent waits for its sound: past it, the attack is
/// given up on (the server ignored it, or the connection is too slow to tell).
pub const ATTACK_ANSWER: i32 = 40;

/// The attacks sent kept waiting for their sounds at most.
const SENT_KEPT: usize = 8;

/// The entities one melee attack hurt that are kept at most.
const STRUCK_KEPT: usize = 8;

/// The sound of an attack the server did not take (`Player.attack`'s `hurtOrSimulate`
/// false, Player.java:989; a deflected projectile, :1014): an answer, but no hit.
pub const NO_DAMAGE_SOUND: &str = "minecraft:entity.player.attack.nodamage";

/// The sounds of an attack the server took, played where the attacker stands
/// (`attackVisualEffects`, `doSweepAttack`): one of them for each attack.
pub const ATTACK_SOUNDS: [&str; 4] = [
    "minecraft:entity.player.attack.crit",
    "minecraft:entity.player.attack.strong",
    "minecraft:entity.player.attack.weak",
    "minecraft:entity.player.attack.sweep",
];

/// Which of the player's own hits make a sound (the Hit Indicator's Sound): a hit, a
/// kill, and whether its projectiles' and explosions' hits count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HitSounds {
    pub hits: bool,
    pub kills: bool,
    pub ranged: bool,
}

impl HitSounds {
    /// Whether a damage event that took the log from `before` to `after` sounds a hit
    /// (`on_player`: the entity hurt is a player, which vanilla's own ding already
    /// marks for the player's arrows: not twice).
    pub fn hit(self, before: &HitLog, after: &HitLog, on_player: bool) -> bool {
        let melee = after.last_melee != before.last_melee;
        self.hits && after.last != before.last && (melee || (self.ranged && !on_player))
    }

    /// Whether a kill ([`HitLog::died`]'s answer) sounds.
    pub fn kill(self, died: Option<bool>) -> bool {
        self.kills && died.is_some_and(|melee| melee || self.ranged)
    }
}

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
    /// The player's attacks sent whose sound has not come back, oldest first: the entity
    /// attacked and the tick it was sent at.
    sent: [Option<(i32, i32)>; SENT_KEPT],
    /// One too many attacks waited and the oldest was given up on, its sound perhaps
    /// still to come: until no attack waits, no sound counts.
    unsure: bool,
    /// The entities the last melee attack hurt: the one attacked and a sweep's others
    /// (as many as are kept).
    struck: [Option<i32>; STRUCK_KEPT],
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
        // A sweep's other targets, hurt in the tick of the attack: the same attack. (The
        // same target twice in a tick is two: its invulnerable ticks rule out a sweep.)
        if self
            .last_melee
            .is_none_or(|l| l.tick != tick || l.target == entity)
        {
            self.count_melee(tick);
            self.struck = [None; STRUCK_KEPT];
        }
        if let Some(free) = self.struck.iter_mut().find(|s| s.is_none()) {
            *free = Some(entity);
        }
        self.last_melee = Some(landed);
    }

    /// One more melee hit at `tick` in each combo, or the first.
    fn count_melee(&mut self, tick: i32) {
        let since = self.last_melee.map(|l| tick.wrapping_sub(l.tick));
        for (combo, timeout) in self.combos.iter_mut().zip(COMBO_TIMEOUTS) {
            *combo = match since {
                Some(s) if s <= timeout && *combo > 0 => combo.saturating_add(1),
                _ => 1,
            };
        }
    }

    /// The player sent an attack on `target` at `tick` (`MultiPlayerGameMode.attack`):
    /// it waits for its sound ([`Self::attack_sound`]).
    pub fn attack_sent(&mut self, target: i32, tick: i32) {
        self.expire(tick);
        if self.sent[SENT_KEPT - 1].is_some() {
            self.sent_pop();
            self.unsure = true;
        }
        if let Some(free) = self.sent.iter_mut().find(|s| s.is_none()) {
            *free = Some((target, tick));
        }
    }

    /// Gives up on the attacks that waited longer than [`ATTACK_ANSWER`]: the server
    /// ignored them.
    fn expire(&mut self, tick: i32) {
        while self.sent[0].is_some_and(|(_, at)| tick.wrapping_sub(at) > ATTACK_ANSWER) {
            self.sent_pop();
        }
    }

    /// The oldest attack waiting, taken off; with none left waiting the log is sure again.
    fn sent_pop(&mut self) -> Option<(i32, i32)> {
        let first = self.sent[0].take();
        self.sent.rotate_left(1);
        if self.sent[0].is_none() {
            self.unsure = false;
        }
        first
    }

    /// The server played an attack's sound at `tick` that the session takes for the
    /// player's own (see the module docs): one of [`ATTACK_SOUNDS`] (`taken`), or
    /// [`NO_DAMAGE_SOUND`]. It answers the oldest attack waiting; with none waiting it was
    /// someone else's. An attack taken, with every attack that waited on one entity the
    /// last melee attack hurt (the one attacked or a sweep's other), no damage event of
    /// its own in this tick or the last (which this sound follows), within
    /// [`STRONGER_WINDOW`] of that attack and not hurt since, was a stronger hit on that
    /// entity within its invulnerable ticks: counted as a hit on it. Whether it was.
    pub fn attack_sound(&mut self, tick: i32, taken: bool) -> bool {
        self.expire(tick);
        let (waiting, sure) = (self.sent, !self.unsure);
        if self.sent_pop().is_none() {
            return false;
        }
        let Some(last) = self.last_melee else {
            return false;
        };
        let Some((target, _)) = waiting[0] else {
            return false;
        };
        let one = waiting.iter().flatten().all(|&(t, _)| t == target);
        let struck = self.struck.contains(&Some(target));
        let since = tick.wrapping_sub(last.tick);
        let hurt_since = self
            .last_hurt
            .is_some_and(|h| h.wrapping_sub(last.tick) >= 0);
        if !taken
            || !sure
            || !one
            || !struck
            || !(2..=STRONGER_WINDOW).contains(&since)
            || hurt_since
        {
            return false;
        }
        self.count_melee(tick);
        self.struck = [None; STRUCK_KEPT];
        self.struck[0] = Some(target);
        let landed = Landed {
            tick,
            target,
            killed: false,
        };
        self.last = Some(landed);
        self.last_melee = Some(landed);
        self.credited = Some((target, tick));
        true
    }

    /// The player was hurt: a damage event on it, or its health set lower.
    pub fn hurt(&mut self, tick: i32) {
        self.last_hurt = Some(tick);
        self.combos = [0; COMBO_TIMEOUTS.len()];
    }

    /// `entity` died (entity event 3): a kill, if the player's hit on it was the last
    /// damage it took, a tick ago at most. Whether it was, and if so whether by melee.
    pub fn died(&mut self, entity: i32, tick: i32) -> Option<bool> {
        let (target, at) = self.credited?;
        if target != entity || !(0..=1).contains(&tick.wrapping_sub(at)) {
            return None;
        }
        self.credited = None;
        for landed in [&mut self.last, &mut self.last_melee].into_iter().flatten() {
            if (landed.target, landed.tick) == (target, at) {
                landed.killed = true;
            }
        }
        Some(
            self.last_melee
                .is_some_and(|l| (l.target, l.tick) == (target, at)),
        )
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
    const BOAT: i32 = 50;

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
    fn a_sweep_is_one_attack_and_a_stronger_hit_is_one_more() {
        let mut log = HitLog::default();
        // A sweep: the target and two more hurt in the same tick.
        log.attack_sent(ARROW, 98);
        for target in [ZOMBIE, OTHER, ARROW] {
            hit(&mut log, target, 100);
        }
        assert_eq!(log.combo(1, 100), 1);
        assert_eq!(log.last_melee.map(|l| l.target), Some(ARROW));
        // (The same target again in that tick is another attack, as two ticks' hits
        // may arrive together.)
        let mut twice = log;
        hit(&mut twice, ARROW, 100);
        assert_eq!(twice.combo(1, 100), 2);
        // The attack's sound right after its damage event: the same hit, and the answer
        // to its attack.
        assert!(!log.attack_sound(101, true));
        assert_eq!(log.combo(1, 101), 1);
        // An attack on one of them, and five ticks on, its sound with no damage event:
        // a stronger hit within its invulnerable ticks, counted on it.
        log.attack_sent(ZOMBIE, 103);
        assert!(log.attack_sound(105, true));
        assert_eq!(log.combo(1, 105), 2);
        let stronger = Landed {
            tick: 105,
            target: ZOMBIE,
            killed: false,
        };
        assert_eq!((log.last, log.last_melee), (Some(stronger), Some(stronger)));
        // Its target dying of it is the player's kill, by melee.
        assert_eq!(log.died(ZOMBIE, 106), Some(true));
        // That stronger hit hurt the zombie alone.
        let mut other = log;
        other.attack_sent(OTHER, 107);
        assert!(!other.attack_sound(108, true));
        // Past the window, or hurt since: not a stronger hit.
        log.attack_sent(ZOMBIE, 110);
        assert!(!log.attack_sound(105 + STRONGER_WINDOW + 1, true));
        hit(&mut log, ZOMBIE, 200);
        log.hurt(201);
        log.attack_sent(ZOMBIE, 202);
        assert!(!log.attack_sound(205, true));
        // An attack the server did not take: answered, no hit.
        hit(&mut log, ZOMBIE, 210);
        log.attack_sent(ZOMBIE, 211);
        assert!(!log.attack_sound(213, false));
        assert_eq!(log.combo(1, 213), 1);
        let mut none = HitLog::default();
        none.attack_sent(ZOMBIE, 3);
        assert!(!none.attack_sound(5, true));
        // The next attack after the hurt starts again.
        hit(&mut log, ZOMBIE, 220);
        assert_eq!(log.combo(1, 220), 2, "one before, within the timeout");
    }

    /// Someone else's attack near the player, or its own on a boat, in the window: none
    /// of its stronger hits.
    #[test]
    fn only_the_players_own_attack_on_what_it_hurt_is_a_stronger_hit() {
        // A sweep: the zombie attacked, the other hurt besides.
        let mut first = HitLog::default();
        first.attack_sent(ZOMBIE, 98);
        hit(&mut first, ZOMBIE, 100);
        hit(&mut first, OTHER, 100);
        assert!(!first.attack_sound(100, true));
        // No attack of the player's waits: another player's sound where it stands.
        let mut log = first;
        assert!(!log.attack_sound(105, true));
        assert_eq!(log.combo(1, 105), 1);
        // Its attack on a boat (no damage event, but a sound).
        let mut log = first;
        log.attack_sent(BOAT, 103);
        assert!(!log.attack_sound(105, true));
        assert_eq!(log.combo(1, 105), 1);
        // Two waiting, the boat's and the zombie's: either may be the one answered.
        let mut log = first;
        log.attack_sent(BOAT, 102);
        log.attack_sent(ZOMBIE, 103);
        assert!(!log.attack_sound(105, true));
        // Its answer comes next, the boat's taken off first: the zombie's is alone.
        assert!(log.attack_sound(106, true));
        // Two waiting on two the sweep hurt: either too.
        let mut log = first;
        log.attack_sent(OTHER, 102);
        log.attack_sent(ZOMBIE, 103);
        assert!(!log.attack_sound(105, true));
        assert!(log.attack_sound(106, true));
        assert_eq!(log.last_melee.map(|l| l.target), Some(ZOMBIE));
        // The sweep's other alone: a stronger hit on it; not once the next attack has
        // hurt the zombie alone.
        let mut log = first;
        log.attack_sent(OTHER, 103);
        assert!(log.attack_sound(105, true));
        assert_eq!(log.last_melee.map(|l| l.target), Some(OTHER));
        let mut log = first;
        hit(&mut log, ZOMBIE, 103);
        log.attack_sent(OTHER, 104);
        assert!(!log.attack_sound(106, true));
        // An attack the server ignored, on the zombie, then one on the boat answered:
        // the zombie's waits on, but the boat's is there too.
        let mut log = first;
        log.attack_sent(ZOMBIE, 102);
        log.attack_sent(BOAT, 103);
        assert!(!log.attack_sound(105, true));
        assert!(
            !log.attack_sound(106, true),
            "nothing waits on the zombie alone"
        );
        assert_eq!(log.combo(1, 106), 1);
        // Two on the zombie: one sound each, both counted (the second ten ticks after
        // the first stronger one is still within its window).
        let mut log = first;
        log.attack_sent(ZOMBIE, 102);
        log.attack_sent(ZOMBIE, 104);
        assert!(log.attack_sound(104, true) && log.attack_sound(106, true));
        assert_eq!(log.combo(1, 106), 3);
        assert!(
            !log.attack_sound(107, true),
            "two sounds answered two attacks"
        );
    }

    /// An attack the server ignored is given up on after [`ATTACK_ANSWER`]; one too many
    /// waiting leaves the log unsure until none waits.
    #[test]
    fn unanswered_attacks_are_given_up_on_and_one_too_many_counts_nothing_until_none_waits() {
        // An attack on a boat the server ignored, then a stronger hit's sound on the
        // target: the boat's waits for 40 ticks, then it is given up on.
        let mut first = HitLog::default();
        first.attack_sent(OTHER, 99);
        hit(&mut first, ZOMBIE, 130);
        first.attack_sent(ZOMBIE, 136);
        let mut log = first;
        assert!(!log.attack_sound(99 + ATTACK_ANSWER, true));
        let mut log = first;
        assert!(log.attack_sound(100 + ATTACK_ANSWER, true));
        // One too many waiting: the oldest given up on, its sound perhaps to come.
        let mut log = HitLog::default();
        hit(&mut log, ZOMBIE, 100);
        for _ in 0..=SENT_KEPT {
            log.attack_sent(ZOMBIE, 101);
        }
        for _ in 0..SENT_KEPT {
            assert!(!log.attack_sound(103, true));
        }
        // None waits: sure again.
        log.attack_sent(ZOMBIE, 104);
        assert!(log.attack_sound(106, true));
    }

    #[test]
    fn hits_and_kills_sound_as_set() {
        let all = HitSounds {
            hits: true,
            kills: true,
            ranged: true,
        };
        let melee_only = HitSounds {
            ranged: false,
            ..all
        };
        let before = HitLog::default();
        let mut melee = before;
        hit(&mut melee, ZOMBIE, 10);
        let mut ranged = before;
        ranged.damage_event(ME, 10, ZOMBIE, ME, ARROW, false);
        let mut other = before;
        other.damage_event(ME, 10, ZOMBIE, OTHER, OTHER, false);
        assert!(all.hit(&before, &melee, false) && all.hit(&before, &ranged, false));
        assert!(melee_only.hit(&before, &melee, true) && !melee_only.hit(&before, &ranged, false));
        // An arrow's hit on a player: vanilla's ding already.
        assert!(!all.hit(&before, &ranged, true));
        assert!(!all.hit(&before, &other, false) && !all.hit(&melee, &melee, false));
        let quiet = HitSounds { hits: false, ..all };
        assert!(!quiet.hit(&before, &melee, false) && quiet.kill(Some(true)));
        assert!(all.kill(Some(false)) && !melee_only.kill(Some(false)));
        assert!(melee_only.kill(Some(true)) && !all.kill(None));
        assert!(!HitSounds::default().kill(Some(true)));
    }

    #[test]
    fn a_death_right_after_the_players_hit_is_its_kill() {
        let mut log = HitLog::default();
        hit(&mut log, ZOMBIE, 50);
        // Another entity's death is not.
        assert_eq!(log.died(OTHER, 50), None);
        assert!(!log.last.unwrap().killed);
        assert_eq!(log.died(ZOMBIE, 51), Some(true));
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
        assert_eq!(log.died(OTHER, 80), Some(false));
        assert!(log.last.unwrap().killed);
        assert_eq!(
            log.last_melee.map(|l| (l.tick, l.killed)),
            Some((70, false))
        );
    }
}
