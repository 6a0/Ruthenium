//! Using items, attacking and breaking blocks, as the client does it
//! (`Minecraft.startUseItem`, `startAttack`, `continueAttack`, `pickBlockOrEntity`, the
//! hands' part of `handleKeybinds` with the drop key, and `MultiPlayerGameMode`'s
//! `useItem`, `useItemOn`, `interact`, `releaseUsingItem`, `attack`, `piercingAttack`,
//! `dropItem` and the block breaking: `startDestroyBlock`, `continueDestroyBlock`,
//! `stopDestroyBlock`, `destroyBlock`):
//! the packets in vanilla's order, and the client's own prediction of what each item
//! does (`Item.use` and its overrides on the client side), which starts and stops the
//! use that slows the player, of what an attack does to the attacker (see
//! [`LocalPlayer::attack`]), and of the block a player breaks disappearing (see
//! [`crate::predict`]).
//!
//! A right click on a block asks the block first ([`crate::block`]: doors open,
//! buttons press, cakes are eaten...), then the item ([`crate::place`] places blocks,
//! [`crate::use_on`] runs the other items' `useOn` and the block transformers); what
//! either changes is predicted, with the neighbours' shape updates.
//!
//! Buckets are [`crate::bucket`]'s. Not predicted yet (the server's answer still
//! arrives): what entities do when used (beyond armor stands taking the click), the
//! world border, riding.

use ruthenium_audio::SoundSource;
use ruthenium_protocol::packets::play;

use crate::blocks::{BlockTags, Blocks};
use crate::entity::click::{Click, ClickState, Lookup};
use crate::entity::{Entities, PlayerInfos, Touched};
use crate::inventory::{Hand, Inventory};
use crate::item::{Class, Items, Stack};
use crate::mining;
use crate::pick::{self, BlockHit, Direction, FluidMode, HitResult};
use crate::player::{Env, LocalPlayer};
use crate::predict::Predictions;
use crate::sound::{PlayerSound, SoundAt, UseSound};
use crate::world::Level;

/// The local outcome of an interaction, including who starts its swing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Successful with a predicted swing.
    Success,
    /// Consumes the click without starting a local swing (CONSUME or SUCCESS_SERVER).
    Consume,
    Fail,
    Pass,
    /// `TRY_WITH_EMPTY_HAND`: a block's `useItemOn` has nothing for the item, and
    /// the main hand goes on to `useWithoutItem`.
    TryEmptyHand,
}

impl Outcome {
    /// `consumesAction`.
    pub fn consumes_action(self) -> bool {
        matches!(self, Outcome::Success | Outcome::Consume)
    }
}

/// The use-related keys: whether use is held, and the presses not yet read
/// (`KeyMapping.clickCount`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UseKeys {
    pub use_down: bool,
    pub attack_down: bool,
    pub use_clicks: u32,
    pub swap_clicks: u32,
    pub attack_clicks: u32,
    pub pick_clicks: u32,
    /// Presses of the drop key (Q).
    pub drop_clicks: u32,
    /// Either Ctrl key is held (`Minecraft.hasControlDown`, read as the tick runs): a
    /// drop takes the whole stack, a pick takes the block's data.
    pub control_down: bool,
    /// Presses of Select On Hotbar (`keySpectatorHotbar`, the middle button as pick
    /// block is), and those `handleKeybinds` took for the spectator menu this tick
    /// (`onHotbarActionKeyPressed`, the caller's to hand on). A player who is not a
    /// spectator, or is using an item, leaves them for later, as vanilla's do.
    pub spectator_hotbar_clicks: u32,
    pub spectator_hotbar_taken: u32,
}

/// What the client's item use, attacks and block breaking keep between ticks:
/// `Minecraft.rightClickDelay` and `missTime`, and `MultiPlayerGameMode`'s
/// `carriedIndex` and breaking state.
#[derive(Debug, Clone)]
pub struct GameMode {
    pub right_click_delay: i32,
    /// Ticks an attack click is ignored for after a miss (10; 10000 while a screen is
    /// open, until the attack key is let go).
    pub miss_time: i32,
    /// The hotbar slot last sent (0 for a new game mode).
    pub carried_index: i32,
    /// The block being broken (`destroyBlockPos`, kept after it ends), and the item it
    /// is broken with.
    pub destroy_pos: [i32; 3],
    destroying_item: Stack,
    /// How much of it is broken (1 breaks it), and the ticks spent on it.
    pub destroy_progress: f32,
    pub destroy_ticks: f32,
    /// Ticks before breaking goes on, after a block broke (and after a creative
    /// player's hit).
    pub destroy_delay: i32,
    destroy_direction: Option<Direction>,
    /// `isDestroying`: a block is being broken (and the use key waits).
    pub is_destroying: bool,
    /// The last `destroyBlockProgress` the breaking made, not yet handed to the
    /// level's cracks (`ClientLevel.destroyingBlocks`): the block and its stage, none
    /// (-1) once breaking is given up or the block is broken. The cracks follow these
    /// calls, not `isDestroying`: a block that came back (the server refused to break
    /// it) is broken again with `isDestroying` false, and cracks
    /// (`MultiPlayerGameMode.java:281`).
    pub cracks: Option<([i32; 3], i32)>,
    /// The entities attacked (`ServerboundAttackPacket` sent) since the session last
    /// took them: the Combo Counter waits for their sounds (`ruthenium_sim::hits`).
    pub attacked: Vec<i32>,
}

impl Default for GameMode {
    fn default() -> GameMode {
        GameMode {
            right_click_delay: 0,
            miss_time: 0,
            carried_index: 0,
            destroy_pos: [-1, -1, -1],
            destroying_item: Stack::empty(),
            destroy_progress: 0.0,
            destroy_ticks: 0.0,
            destroy_delay: 0,
            destroy_direction: None,
            is_destroying: false,
            cracks: None,
            attacked: Vec::new(),
        }
    }
}

/// The world around the player that item use and breaking read, and the level they
/// change (through the predictions).
#[derive(Debug)]
pub struct World<'a> {
    pub level: &'a mut Level,
    pub predictions: &'a mut Predictions,
    pub blocks: &'a Blocks,
    pub tags: &'a BlockTags,
    pub entities: &'a Entities,
    /// The client's fluid shapes (vanilla caches each at the height it was first met).
    pub fluid_shapes: &'a pick::FluidShapes,
    /// The player list (spectators don't stop blocks being placed).
    pub players: Option<&'a PlayerInfos>,
    /// The local player's position and box as the current action began: predicted
    /// blocks keep the position, and the box stops blocks being placed in it (unless
    /// it spectates).
    pub player_position: [f64; 3],
    pub player_box: Option<crate::shape::Aabb>,
    /// The level's shape updates under way.
    pub updates: crate::block::level::ShapeUpdates,
    /// The items' defaults, for stacks an action makes (an emptied bucket).
    pub items: Option<&'a crate::item::Items>,
    /// The item tags (none known without them).
    pub item_tags: Option<&'a crate::item::ItemTags>,
    /// The block transformers (axes, shovels, hoes; none known without them).
    pub transformers: Option<&'a crate::use_on::Transformers>,
    /// The recipe property sets (none known without them).
    pub recipe_sets: Option<&'a crate::item::RecipeSets>,
    /// When set, every `setBlock` call made while an action is predicted (position,
    /// state, flags, update limit), in the order made (tests compare it with
    /// vanilla's).
    pub set_log: Option<Vec<crate::block::level::SetCall>>,
    /// The block sounds the actions made, for the session to play.
    pub sounds: Vec<crate::sound::BlockSound>,
    /// The other sounds they made that the client plays itself, for the session too.
    pub use_sounds: Vec<UseSound>,
    /// The level events they made for the player (`level.levelEvent(player, ...)`: the
    /// server sends them to the others only), with no data: wax and scrape particles.
    pub level_events: Vec<(i32, [i32; 3])>,
    /// The dimension's environment (water doesn't evaporate without it).
    pub environment: Option<&'a crate::environment::Environment>,
    /// The player's UUID, as its animals name their owner.
    pub uuid: u128,
    /// What clicks changed of the entities clicked, for the caller to put back
    /// ([`World::take_click_changes`]).
    click_changes: ClickChanges,
    /// `LocalPlayer.openItemGui`: a writable book was used this tick in this hand, so
    /// the client opens `BookEditScreen` (`WritableBookItem.java:17`,
    /// `LocalPlayer.java:673-678`).
    pub open_book_edit: Option<Hand>,
    /// `LocalPlayer.openMinecartCommandBlock`: a command block minecart was clicked
    /// this tick, so the client opens its screen.
    pub open_command_cart: Option<i32>,
}

/// What clicks changed of the entities clicked on the client (their health, equipment,
/// leash...), to be put back once the click's world is done with.
#[derive(Debug, Default)]
#[must_use]
pub struct ClickChanges(Vec<(i32, ClickState)>);

impl ClickChanges {
    /// Puts the changes back on the entities. Those that left the level with the click
    /// (scooped up in a bucket) are taken out, and returned.
    pub fn apply(self, entities: &mut Entities) -> Vec<i32> {
        let mut gone = Vec::new();
        for (id, s) in self.0 {
            if s.freed {
                entities.free_leashed_to(id);
            }
            if s.discarded {
                entities.remove(id);
                gone.push(id);
            } else if let Some(e) = entities.get_mut(id) {
                e.set_click_state(s);
            }
        }
        gone
    }
}

impl<'a> World<'a> {
    /// The world of one tick's actions.
    pub fn new(
        level: &'a mut Level,
        predictions: &'a mut Predictions,
        blocks: &'a Blocks,
        tags: &'a BlockTags,
        entities: &'a Entities,
        fluid_shapes: &'a pick::FluidShapes,
    ) -> World<'a> {
        World {
            level,
            predictions,
            blocks,
            tags,
            entities,
            fluid_shapes,
            players: None,
            player_position: [0.0; 3],
            player_box: None,
            updates: Default::default(),
            items: None,
            item_tags: None,
            transformers: None,
            recipe_sets: None,
            set_log: None,
            sounds: Vec::new(),
            use_sounds: Vec::new(),
            level_events: Vec::new(),
            environment: None,
            uuid: 0,
            click_changes: ClickChanges::default(),
            open_book_edit: None,
            open_command_cart: None,
        }
    }

    /// What clicks changed of the entities, to put back on them.
    pub fn take_click_changes(&mut self) -> ClickChanges {
        std::mem::take(&mut self.click_changes)
    }

    /// The dimension's environment.
    pub fn with_environment(mut self, e: &'a crate::environment::Environment) -> World<'a> {
        self.environment = Some(e);
        self
    }

    /// `gameplay/water_evaporates` at a block (the nether's): water poured there is
    /// gone at once.
    pub fn water_evaporates(&self, pos: [i32; 3]) -> bool {
        self.environment
            .is_some_and(|e| e.water_evaporates(self.level.biome_id(pos)))
    }

    /// The recipe property sets.
    pub fn with_recipe_sets(mut self, sets: &'a crate::item::RecipeSets) -> World<'a> {
        self.recipe_sets = Some(sets);
        self
    }

    /// Whether a stack's item is in a recipe property set (`minecraft:campfire_input`).
    pub fn in_recipe_set(&self, stack: &Stack, key: &str) -> bool {
        self.recipe_sets.is_some_and(|s| s.contains(key, stack))
    }

    /// The block transformers.
    pub fn with_transformers(mut self, t: &'a crate::use_on::Transformers) -> World<'a> {
        self.transformers = Some(t);
        self
    }

    /// The player's UUID.
    pub fn with_uuid(mut self, uuid: u128) -> World<'a> {
        self.uuid = uuid;
        self
    }

    /// The item tags.
    pub fn with_item_tags(mut self, tags: &'a crate::item::ItemTags) -> World<'a> {
        self.item_tags = Some(tags);
        self
    }

    /// `ItemStack.is(tag)` for an item tag (`minecraft:bookshelf_books`).
    pub fn item_is(&self, stack: &Stack, tag: &str) -> bool {
        self.item_tags.is_some_and(|t| t.is(stack, tag))
    }

    /// The items' defaults.
    pub fn with_items(mut self, items: &'a crate::item::Items) -> World<'a> {
        self.items = Some(items);
        self
    }

    /// A new stack of an item, by name (empty without the items' defaults).
    pub fn new_stack(&self, name: &str, count: i32) -> Stack {
        let id =
            ruthenium_data::v26_3::registries::Item::from_name(name).map_or(0, |i| i.id() as i32);
        self.items
            .map_or_else(Stack::empty, |items| items.new_stack(id, count))
    }

    /// The player list, for spectators.
    pub fn with_players(mut self, players: &'a PlayerInfos) -> World<'a> {
        self.players = Some(players);
        self
    }

    /// Where the local player is as an action begins.
    pub fn track_player(&mut self, p: &LocalPlayer) {
        self.player_position = p.position;
        self.player_box = (!p.spectator).then(|| p.bounding_box());
    }

    /// The level as movement and picking read it.
    pub fn env(&self) -> Env<'_> {
        Env {
            level: self.level,
            blocks: self.blocks,
            tags: self.tags,
            colliders: &[],
            others: None,
        }
    }

    fn block(&self, pos: [i32; 3]) -> u32 {
        self.level.block(pos[0], pos[1], pos[2])
    }

    fn is_air(&self, pos: [i32; 3]) -> bool {
        self.blocks.is_air(self.block(pos))
    }
}

impl GameMode {
    /// The face of the block being broken (`destroyDirection`), for the piece a first
    /// hit knocks off it.
    pub(crate) fn particle_destroy_face(&self) -> Option<Direction> {
        self.destroy_direction
    }

    /// `Minecraft.tick`: the use delay counts down.
    pub fn tick_delay(&mut self) {
        if self.right_click_delay > 0 {
            self.right_click_delay -= 1;
        }
    }

    /// A screen is open this tick (`Minecraft.tick`): attacks wait for the attack key
    /// to be let go once it closes. `handleKeybinds` doesn't run.
    pub fn screen_open(&mut self) {
        self.miss_time = 10000;
    }

    /// `ensureHasSentCarriedItem` (and `MultiPlayerGameMode.tick`).
    pub fn ensure_carried(&mut self, inventory: &Inventory, out: &mut Vec<Vec<u8>>) {
        if inventory.selected != self.carried_index {
            self.carried_index = inventory.selected;
            out.push(play::set_carried_item(self.carried_index));
        }
    }

    /// `handleKeybinds` from the off-hand key to `continueAttack` (the hotbar keys,
    /// read before, are the caller's): swap hands, drop, then the attack, use and pick
    /// block presses, then `missTime` counts down. `hit` is this tick's pick.
    pub fn handle_keybinds(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hit: &HitResult,
        keys: &mut UseKeys,
        out: &mut Vec<Vec<u8>>,
    ) {
        w.track_player(p);
        while keys.swap_clicks > 0 {
            keys.swap_clicks -= 1;
            if !p.spectator {
                out.push(play::player_action(
                    play::ACTION_SWAP_ITEM_WITH_OFFHAND,
                    [0; 3],
                    play::DOWN,
                    0,
                ));
            }
        }
        while keys.drop_clicks > 0 {
            keys.drop_clicks -= 1;
            if !p.spectator {
                self.drop_item(p, keys.control_down, out);
            }
        }
        let mut instant_attack = false;
        if p.is_using_item() {
            if !keys.use_down {
                self.release_using_item(p, w, out);
            }
            keys.attack_clicks = 0;
            keys.use_clicks = 0;
            keys.pick_clicks = 0;
        } else {
            while keys.attack_clicks > 0 {
                keys.attack_clicks -= 1;
                instant_attack |= self.start_attack(p, w, hit, out);
            }
            while keys.use_clicks > 0 {
                keys.use_clicks -= 1;
                self.start_use_item(p, w, hit, out);
            }
            while keys.pick_clicks > 0 {
                keys.pick_clicks -= 1;
                pick_block_or_entity(hit, keys.control_down, out);
            }
            if p.spectator {
                keys.spectator_hotbar_taken += std::mem::take(&mut keys.spectator_hotbar_clicks);
            }
        }
        if keys.use_down && self.right_click_delay == 0 && !p.is_using_item() {
            self.start_use_item(p, w, hit, out);
        }
        // No screen is open and the mouse is grabbed while this runs.
        self.continue_attack(p, w, hit, !instant_attack && keys.attack_down, out);
        if self.miss_time > 0 {
            self.miss_time -= 1;
        }
    }

    /// `MultiPlayerGameMode.dropItem` (`MultiPlayerGameMode.java:583`): the client takes
    /// one item, or the whole stack, from the selected slot at once
    /// (`Inventory.removeFromSelected`), sends the held slot if it changed and then the
    /// drop (`DROP_ALL_ITEMS` or `DROP_ITEM`), and swings the main hand if something
    /// was there (`swing(MAIN_HAND, DEFAULT, false)`: on the client a swing that sends
    /// nothing). An empty hand still sends the drop. The server takes the same from
    /// its slot and, expecting the client's prediction, sends no slot back
    /// (`ServerPlayer.drop`'s `setRemoteSlot`). Nothing throttles these (the drop spam
    /// throttler is the creative screen's, `LocalPlayer.canDropItems`).
    pub fn drop_item(&mut self, p: &mut LocalPlayer, all: bool, out: &mut Vec<Vec<u8>>) {
        let action = if all {
            play::ACTION_DROP_ALL_ITEMS
        } else {
            play::ACTION_DROP_ITEM
        };
        let prediction = p.inventory.remove_from_selected(all);
        self.ensure_carried(&p.inventory, out);
        out.push(play::player_action(action, [0; 3], play::DOWN, 0));
        if !prediction.is_empty() {
            p.swing(Hand::Main, crate::item::DEFAULT_SWING);
        }
    }

    /// `Minecraft.startAttack`: one attack click. True when it broke a block at once
    /// (`instantAttack`), which keeps `continueAttack` from running this tick.
    pub fn start_attack(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hit: &HitResult,
        out: &mut Vec<Vec<u8>>,
    ) -> bool {
        // A miss's penalty swallows the click, as do hands busy paddling a boat.
        if self.miss_time > 0 || p.hands_busy {
            return false;
        }
        if p.game_type() == play::SPECTATOR {
            let id = match *hit {
                HitResult::Entity { id, .. } => Some(id),
                HitResult::Block(_) => None,
            };
            out.push(play::spectator_action(id));
            return true;
        }
        // Every item is enabled (no experimental features are tracked).
        let held = p.hand(Hand::Main).clone();
        if p.cannot_attack_with_item(&held, 0) {
            return false;
        }
        let mut end_attack = false;
        if held.c.piercing_weapon {
            // `piercingAttack`: a jab, without `Attack` or `Punch`.
            self.ensure_carried(&p.inventory, out);
            out.push(play::player_action(
                play::ACTION_STAB,
                [0; 3],
                play::DOWN,
                0,
            ));
            p.on_attack();
            p.swing(Hand::Main, held.c.attack_swing());
            // `PiercingWeapon.makeSound`.
            if let Some(event) = held.c.jab_sound.as_ref().and_then(|s| s.event()) {
                w.use_sounds.push(UseSound::player(p.position, event));
            }
            return true;
        }
        match *hit {
            HitResult::Entity { id, location } => {
                let in_range = held
                    .c
                    .attack_range
                    .is_none_or(|r| r.is_in_range(p.eye_position(), location, p.creative));
                if in_range && let Some(target) = w.entities.entity_or_part(id) {
                    // A dragon's part takes the attack for its dragon on the server; on
                    // the client its `hurtClient` is `Entity`'s, false.
                    let hurts = match target {
                        Touched::Entity(e) => e.info().hurt_by_attack,
                        Touched::DragonPart(_) => false,
                    };
                    self.attack(p, id, hurts, out);
                }
            }
            HitResult::Block(ref b) if !b.miss && !w.is_air(b.pos) => {
                self.start_destroy_block(p, w, b.pos, b.direction, out);
                // A block that broke at once ends the attack: holding the key doesn't
                // dig on this tick.
                end_attack = w.is_air(b.pos);
            }
            HitResult::Block(_) => {
                if p.game_type() != play::CREATIVE {
                    self.miss_time = 10;
                }
                p.reset_attack_strength_ticker();
            }
        }
        p.swing(Hand::Main, held.c.attack_swing());
        out.push(play::punch());
        end_attack
    }

    /// `MultiPlayerGameMode.attack`: the packet, the client's side of the attack, and
    /// the attack strength starting over; a creative player's hit holds off breaking.
    fn attack(&mut self, p: &mut LocalPlayer, id: i32, hurts: bool, out: &mut Vec<Vec<u8>>) {
        self.ensure_carried(&p.inventory, out);
        out.push(play::attack(id));
        self.attacked.push(id);
        p.attack(hurts);
        p.reset_attack_strength_ticker();
        if p.abilities.instabuild {
            self.destroy_delay = 5;
        }
    }

    /// `Minecraft.continueAttack`: letting go of the attack key ends a miss's penalty;
    /// holding it on a block breaks it (with a `Punch` each tick it goes on), and
    /// anything else stops breaking.
    fn continue_attack(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hit: &HitResult,
        down: bool,
        out: &mut Vec<Vec<u8>>,
    ) {
        if !down {
            self.miss_time = 0;
        }
        if self.miss_time > 0 || p.is_using_item() || p.hand(Hand::Main).c.piercing_weapon {
            return;
        }
        match *hit {
            HitResult::Block(ref b) if down && !b.miss => {
                if !w.is_air(b.pos) && self.continue_destroy_block(p, w, b.pos, b.direction, out) {
                    let swing = p.hand(Hand::Main).c.attack_swing();
                    p.swing(Hand::Main, swing);
                    out.push(play::punch());
                }
            }
            _ => self.stop_destroy_block(p, out),
        }
    }

    /// `startDestroyBlock`: an attack click on a block. In creative mode it breaks
    /// at once; otherwise breaking starts (the block it was on given up), or a block
    /// that breaks at once does. False if the player may not break it.
    pub fn start_destroy_block(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        pos: [i32; 3],
        direction: Direction,
        out: &mut Vec<Vec<u8>>,
    ) -> bool {
        if p.block_action_restricted(w.block(pos), w.tags) {
            return false;
        }
        if !w.level.border.block_within_bounds(pos) {
            return false;
        }
        let face = i32::from(direction.id());
        if p.abilities.instabuild {
            let sequence = w.predictions.start();
            self.destroy_block(p, w, pos);
            w.predictions.end();
            out.push(play::player_action(
                play::ACTION_START_DESTROY_BLOCK,
                pos,
                face,
                sequence,
            ));
            self.destroy_delay = 5;
        } else if !self.is_destroying || !self.same_destroy_target(p, pos) {
            if self.is_destroying {
                // The old block, given up, with the new block's face.
                out.push(play::player_action(
                    play::ACTION_ABORT_DESTROY_BLOCK,
                    self.destroy_pos,
                    face,
                    0,
                ));
            }
            let state = w.block(pos);
            let sequence = w.predictions.start();
            let not_air = !w.blocks.is_air(state);
            if not_air && self.destroy_progress == 0.0 {
                block_attacked(p, w, pos, state);
            }
            if not_air && p.destroy_progress(state, w.blocks, w.tags) >= 1.0 {
                self.destroy_block(p, w, pos);
            } else {
                self.is_destroying = true;
                self.destroy_pos = pos;
                self.destroy_direction = Some(direction);
                self.destroying_item = p.hand(Hand::Main).clone();
                self.destroy_progress = 0.0;
                self.destroy_ticks = 0.0;
                // No cracks yet (stage -1 at no progress, `MultiPlayerGameMode.java:204`).
                self.cracks = Some((pos, self.destroy_stage()));
                // `addBreakingBlockEffects` with its sound.
                w.sounds.push(crate::sound::BlockSound::Hit { pos, state });
            }
            w.predictions.end();
            out.push(play::player_action(
                play::ACTION_START_DESTROY_BLOCK,
                pos,
                face,
                sequence,
            ));
        }
        true
    }

    /// `continueDestroyBlock`: the attack key held on a block, each tick. Breaking
    /// goes on (a creative player breaks a block every sixth tick), finishes the
    /// block, turns to the face looked at, or starts on another block. False when the
    /// block it was on has gone.
    fn continue_destroy_block(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        pos: [i32; 3],
        direction: Direction,
        out: &mut Vec<Vec<u8>>,
    ) -> bool {
        self.ensure_carried(&p.inventory, out);
        if self.destroy_delay > 0 {
            self.destroy_delay -= 1;
            return true;
        }
        let face = i32::from(direction.id());
        if p.abilities.instabuild && w.level.border.block_within_bounds(pos) {
            self.destroy_delay = 5;
            let sequence = w.predictions.start();
            self.destroy_block(p, w, pos);
            w.predictions.end();
            out.push(play::player_action(
                play::ACTION_START_DESTROY_BLOCK,
                pos,
                face,
                sequence,
            ));
            return true;
        }
        if !self.same_destroy_target(p, pos) {
            return self.start_destroy_block(p, w, pos, direction, out);
        }
        let state = w.block(pos);
        if w.blocks.is_air(state) {
            self.is_destroying = false;
            return false;
        }
        self.destroy_progress += p.destroy_progress(state, w.blocks, w.tags);
        self.destroy_ticks += 1.0;
        if self.destroy_progress >= 1.0 {
            self.is_destroying = false;
            let sequence = w.predictions.start();
            self.destroy_block(p, w, pos);
            w.predictions.end();
            out.push(play::player_action(
                play::ACTION_STOP_DESTROY_BLOCK,
                pos,
                face,
                sequence,
            ));
            self.destroy_direction = None;
            self.destroy_progress = 0.0;
            self.destroy_ticks = 0.0;
            self.destroy_delay = 5;
        } else if self.destroy_direction != Some(direction) {
            self.destroy_direction = Some(direction);
            out.push(play::player_action(
                play::ACTION_CHANGE_DESTROY_DIRECTION,
                pos,
                face,
                0,
            ));
        }
        // Each tick on the same block, broken or not, and whether or not
        // `isDestroying` (`MultiPlayerGameMode.java:281`).
        self.cracks = Some((self.destroy_pos, self.destroy_stage()));
        true
    }

    /// `stopDestroyBlock`: breaking given up (the key let go, the crosshair off the
    /// block, a teleport, the game paused).
    pub fn stop_destroy_block(&mut self, p: &mut LocalPlayer, out: &mut Vec<Vec<u8>>) {
        if self.is_destroying {
            out.push(play::player_action(
                play::ACTION_ABORT_DESTROY_BLOCK,
                self.destroy_pos,
                play::DOWN,
                0,
            ));
            self.is_destroying = false;
            self.destroy_progress = 0.0;
            self.cracks = Some((self.destroy_pos, -1));
            p.reset_attack_strength_ticker();
        }
    }

    /// `destroyBlock`: the client's own breaking of a block, under the action's
    /// prediction: the block goes (leaving its fluid). True if it did.
    fn destroy_block(&mut self, p: &LocalPlayer, w: &mut World<'_>, pos: [i32; 3]) -> bool {
        let old = w.block(pos);
        if p.block_action_restricted(old, w.tags)
            || !mining::can_destroy_block(p.hand(Hand::Main), p.abilities.instabuild)
            || w.blocks.is_game_master(old) && !p.can_use_game_master_blocks()
            || w.blocks.is_air(old)
        {
            return false;
        }
        // `playerWillDestroy` and `destroy` only make particles and sounds on the
        // client (the rest is the server's). The fluid stays, and the neighbours hear of
        // it (`UPDATE_ALL_IMMEDIATE`, `MultiPlayerGameMode.java:141`).
        w.sounds
            .push(crate::sound::BlockSound::Break { pos, state: old });
        let left = w.blocks.left_behind(old);
        w.track_player(p);
        w.set_block(pos, left, crate::block::flags::ALL_IMMEDIATE)
    }

    /// `sameDestroyTarget`: the same block, with the same item in hand.
    fn same_destroy_target(&self, p: &LocalPlayer, pos: [i32; 3]) -> bool {
        pos == self.destroy_pos
            && p.hand(Hand::Main)
                .same_item_same_components(&self.destroying_item)
    }

    /// `getDestroyStage`: the breaking overlay's stage, 0 to 9 (and more past the
    /// end), or -1 when nothing is broken.
    pub fn destroy_stage(&self) -> i32 {
        if self.destroy_progress > 0.0 {
            (self.destroy_progress * 10.0) as i32
        } else {
            -1
        }
    }

    /// `MultiPlayerGameMode.releaseUsingItem`.
    pub fn release_using_item(
        &mut self,
        p: &mut LocalPlayer,
        w: &World<'_>,
        out: &mut Vec<Vec<u8>>,
    ) {
        self.ensure_carried(&p.inventory, out);
        out.push(play::player_action(
            play::ACTION_RELEASE_USE_ITEM,
            [0; 3],
            play::DOWN,
            0,
        ));
        let colliders = w.entities.colliders(p);
        let env = crate::player::Env {
            level: w.level,
            blocks: w.blocks,
            tags: w.tags,
            colliders: &colliders,
            others: None,
        };
        p.release_using_item(&env);
    }

    /// `Minecraft.startUseItem`: the main hand, then the off hand, each on what the
    /// crosshair is on and then on its own, until one is used.
    pub fn start_use_item(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hit: &HitResult,
        out: &mut Vec<Vec<u8>>,
    ) {
        // Nothing is used while a block is being broken, nor while paddling a boat.
        if self.is_destroying {
            return;
        }
        self.right_click_delay = 4;
        if p.hands_busy {
            return;
        }
        for hand in Hand::BOTH {
            let held = p.hand(hand).clone();
            match *hit {
                HitResult::Entity { id, location } => {
                    // Nothing outside the world border is used, with either hand.
                    let target = w.entities.entity_or_part(id);
                    if let Some(t) = target
                        && !w
                            .level
                            .border
                            .block_within_bounds(t.position().map(ruthenium_javamath::mth::floor))
                    {
                        return;
                    }
                    if let Some(t) = target
                        && within_entity_range(p, &t.bounding_box())
                    {
                        let outcome = self.interact(p, w, id, location, hand, out);
                        if outcome == Outcome::Success {
                            p.swing(hand, held.c.interact_swing());
                        }
                        if outcome.consumes_action() {
                            return;
                        }
                    }
                }
                HitResult::Block(ref b) if !b.miss => {
                    let count = held.count;
                    match self.use_item_on(p, w, hand, b, out) {
                        Outcome::Success => {
                            // The hand swings, and comes up anew with what is left of
                            // what it held (or with all of it, where nothing is used
                            // up).
                            p.swing(hand, held.c.interact_swing());
                            let now = p.hand(hand);
                            if !now.is_empty() && (now.count != count || p.abilities.instabuild) {
                                p.first_person.item_used(hand == Hand::Off);
                            }
                            return;
                        }
                        Outcome::Consume | Outcome::Fail => return,
                        Outcome::Pass | Outcome::TryEmptyHand => {}
                    }
                }
                HitResult::Block(_) => {}
            }
            if !held.is_empty() {
                let result = self.use_item(p, w, hand, out);
                if result.consumes_action() {
                    if result == Outcome::Success {
                        p.swing(hand, held.c.interact_swing());
                    }
                    p.first_person.item_used(hand == Hand::Off);
                    return;
                }
            }
        }
    }

    /// `MultiPlayerGameMode.interact` and `Player.interactOn`.
    fn interact(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        id: i32,
        location: [f64; 3],
        hand: Hand,
        out: &mut Vec<Vec<u8>>,
    ) -> Outcome {
        let entities = w.entities;
        let Some(target) = entities.entity_or_part(id) else {
            return Outcome::Pass;
        };
        self.ensure_carried(&p.inventory, out);
        let at = target.position();
        let rel = [
            location[0] - at[0],
            location[1] - at[1],
            location[2] - at[2],
        ];
        out.push(play::interact(id, hand.id(), rel, p.secondary_use()));
        if p.game_type() == play::SPECTATOR || p.spectator {
            return Outcome::Pass;
        }
        // A dragon's part: `Entity.interact` finds no leash to tie or cut on it, and
        // it isn't a living entity for the item to be used on, so the click passes.
        let Touched::Entity(e) = target else {
            return Outcome::Pass;
        };
        // What it changed of the entity is kept for the next click and put back on it
        // after (a click before this one in the same tick may have changed it already).
        let changes = &mut w.click_changes.0;
        let mut state = match changes.iter().position(|(i, _)| *i == id) {
            Some(at) => changes.remove(at).1,
            None => ClickState::of(e),
        };
        let outcome = Click {
            e,
            kind: e.info.click,
            s: &mut state,
            p,
            hand,
            look: Lookup {
                items: w.items,
                item_tags: w.item_tags,
                blocks: Some(w.blocks),
                entities,
                uuid: w.uuid,
                thundering: w.level.weather.is_thundering(),
            },
            sounds: &mut w.use_sounds,
        }
        .run();
        if state != ClickState::of(e) {
            w.click_changes.0.push((id, state));
        }
        if e.command_cart.is_some() && outcome == Outcome::Success {
            w.open_command_cart = Some(id);
        }
        outcome
    }

    /// `MultiPlayerGameMode.useItemOn` with `performUseItemOn`.
    fn use_item_on(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hand: Hand,
        b: &BlockHit,
        out: &mut Vec<Vec<u8>>,
    ) -> Outcome {
        self.ensure_carried(&p.inventory, out);
        if !w.level.border.block_within_bounds(b.pos) {
            return Outcome::Fail;
        }
        w.track_player(p);
        let sequence = w.predictions.start();
        let result = perform_use_item_on(p, w, hand, b);
        w.predictions.end();
        let cursor = [
            (b.location[0] - f64::from(b.pos[0])) as f32,
            (b.location[1] - f64::from(b.pos[1])) as f32,
            (b.location[2] - f64::from(b.pos[2])) as f32,
        ];
        out.push(play::use_item_on(
            hand.id(),
            b.pos,
            i32::from(b.direction.id()),
            cursor,
            b.inside,
            b.world_border,
            sequence,
        ));
        result
    }

    /// `MultiPlayerGameMode.useItem`: the item's own use, predicted, then its packet.
    pub fn use_item(
        &mut self,
        p: &mut LocalPlayer,
        w: &mut World<'_>,
        hand: Hand,
        out: &mut Vec<Vec<u8>>,
    ) -> Outcome {
        if p.game_type() == play::SPECTATOR {
            return Outcome::Pass;
        }
        self.ensure_carried(&p.inventory, out);
        let sequence = w.predictions.start();
        let (y_rot, x_rot) = (p.y_rot, p.x_rot);
        let result = if p.cooldowns.is_on_cooldown(p.hand(hand)) {
            Outcome::Pass
        } else {
            stack_use(p, w, hand)
        };
        w.predictions.end();
        out.push(play::use_item(hand.id(), sequence, y_rot, x_rot));
        result
    }
}

/// `Minecraft.pickBlockOrEntity` (`Minecraft.java:2381`): a press of pick block asks
/// the server for the item of the block or the entity under the crosshair
/// (`handlePickItemFromBlock`, `handlePickItemFromEntity`), with its data when Ctrl
/// is held; a miss sends nothing. The server finds or makes the stack and moves the
/// slot (`ServerGamePacketListenerImpl.tryPickItem`), so nothing changes here. An
/// ender dragon's part goes by its own id, as `EntityHitResult.getEntity` is the part
/// (the server's `getEntityOrPart` reads it). Spectators send it too: vanilla doesn't
/// check (its middle button also works the spectator menu, `keySpectatorHotbar`).
fn pick_block_or_entity(hit: &HitResult, include_data: bool, out: &mut Vec<Vec<u8>>) {
    match hit {
        HitResult::Block(b) if b.miss => {}
        HitResult::Block(b) => out.push(play::pick_item_from_block(b.pos, include_data)),
        HitResult::Entity { id, .. } => out.push(play::pick_item_from_entity(*id, include_data)),
    }
}

/// `BlockState.attack` on the client (a redstone ore lights up; the other blocks'
/// attacks are the server's).
fn block_attacked(p: &LocalPlayer, w: &mut World<'_>, pos: [i32; 3], state: u32) {
    w.track_player(p);
    crate::block::attack(w, p, state, pos);
}

/// `Player.isWithinEntityInteractionRange(entity, 0)`: the box's nearest point to the
/// eyes within the entity interaction range.
fn within_entity_range(p: &LocalPlayer, b: &crate::shape::Aabb) -> bool {
    let eye = p.eye_position();
    let mut d = 0.0;
    for i in 0..3 {
        let v = (b.min[i] - eye[i]).max(eye[i] - b.max[i]).max(0.0);
        d += v * v;
    }
    let range = p.attributes.entity_interaction_range.value();
    d < range * range
}

/// `performUseItemOn`: the block's own use (`useItemOn`, then for the main hand
/// `useWithoutItem` when the block has nothing for the item), unless the player
/// sneaks holding something; then the item's `useOn` (whose stack a player building
/// without materials keeps whole).
fn perform_use_item_on(
    p: &mut LocalPlayer,
    w: &mut World<'_>,
    hand: Hand,
    b: &BlockHit,
) -> Outcome {
    if p.game_type() == play::SPECTATOR {
        return Outcome::Success;
    }
    let something = !p.hand(Hand::Main).is_empty() || !p.hand(Hand::Off).is_empty();
    let suppress = p.secondary_use() && something;
    if !suppress {
        // Every block's feature is enabled (none are tracked).
        let state = w.get(b.pos);
        let r = crate::block::use_item_on(w, p, hand, state, b.pos, b);
        if r.consumes_action() {
            return r;
        }
        if r == Outcome::TryEmptyHand && hand == Hand::Main {
            let r = crate::block::use_without_item(w, p, state, b.pos, b);
            if r.consumes_action() {
                return r;
            }
        }
    }
    let stack = p.hand(hand).clone();
    if stack.is_empty() || p.cooldowns.is_on_cooldown(&stack) {
        return Outcome::Pass;
    }
    let result = crate::place::stack_use_on(w, p, hand, b);
    if p.infinite_materials() {
        // The count is put back on the stack that was used, if it is still held.
        let held = p.inventory.hand_mut(hand);
        if held.same_object(&stack) {
            held.count = stack.count;
        }
    }
    result
}

/// `ItemStack.use`: the item's use, and for an item used at once (no use
/// duration), its remainder and cooldown.
fn stack_use(p: &mut LocalPlayer, w: &mut World<'_>, hand: Hand) -> Outcome {
    let before = p.hand(hand).copy();
    let instantly = before.c.use_duration <= 0;
    let (result, transformed) = item_use(p, w, hand);
    if result.consumes_action() {
        if let Some(t) = transformed {
            p.inventory.set_hand(hand, t);
        }
        if instantly {
            p.after_use(hand, &before);
        }
    }
    result
}

/// Whether a press of use (`Minecraft.startUseItem`, `Minecraft.java:1691`) would be
/// taken by the main hand's `useItem` (`item_use`'s outcome a success), so that the off
/// hand is not tried: for the Saturation module's Held Food. It does not change the
/// player. What depends on where the player looks is taken as looking at nothing: a
/// block or an entity in reach (a block item placed, an animal fed), a bucket's, a
/// boat's or a bottle's ray, an ender eye at a portal frame, a riptide trident's water
/// or rain.
/// (`items` knows who may wear an item; without it, anyone.)
pub fn saturation_main_hand_takes_use(p: &LocalPlayer, items: Option<&Items>) -> bool {
    let stack = p.hand(Hand::Main);
    if stack.is_empty() || p.game_type() == play::SPECTATOR || p.cooldowns.is_on_cooldown(stack) {
        return false;
    }
    let infinite = p.infinite_materials();
    match stack.c.class {
        // `plain_use`.
        Class::Plain => {
            if stack.c.consumable.is_some() {
                return stack.c.food.is_none_or(|f| p.can_eat(f.can_always_eat));
            }
            if let Some(e) = stack.c.equippable
                && e.swappable
            {
                return equipment_swap(p, items, stack, e.slot) == Outcome::Success;
            }
            stack.c.blocks_attacks || stack.c.spear.is_some()
        }
        Class::Bow => infinite || projectile(&p.inventory, stack).is_some(),
        Class::Crossbow => stack.c.charged || infinite || projectile(&p.inventory, stack).is_some(),
        Class::Trident => !stack.next_damage_will_break() && stack.c.spin_attack_strength <= 0.0,
        Class::Instrument => stack.c.instrument.is_some(),
        Class::Bundle
        | Class::Spyglass
        | Class::Throwable
        | Class::EnderEye
        | Class::FishingRod
        | Class::Book
        | Class::EmptyMap => true,
        Class::FireworkRocket => p.fall_flying(),
        Class::KnowledgeBook
        | Class::FoodOnAStick
        | Class::Unknown
        | Class::PlaceOnWater
        | Class::Bucket
        | Class::Boat
        | Class::SpawnEgg
        | Class::Bottle => false,
    }
}

/// `Item.use` and its overrides, on the client: the outcome and the stack the hand
/// holds afterwards when it is a new one.
fn item_use(p: &mut LocalPlayer, w: &mut World<'_>, hand: Hand) -> (Outcome, Option<Stack>) {
    let stack = p.hand(hand).clone();
    let infinite = p.infinite_materials();
    let ok = (Outcome::Success, None);
    let consume = (Outcome::Consume, None);
    match stack.c.class {
        Class::Plain => plain_use(p, w.items, hand, &stack),
        Class::Bow => {
            if !infinite && projectile(&p.inventory, &stack).is_none() {
                return (Outcome::Fail, None);
            }
            p.start_using_item(hand);
            consume
        }
        Class::Crossbow => {
            if stack.c.charged {
                // `performShooting` happens on the server.
                consume
            } else if projectile(&p.inventory, &stack).is_some() || infinite {
                p.start_using_item(hand);
                consume
            } else {
                (Outcome::Fail, None)
            }
        }
        Class::Trident => {
            let env = Env {
                level: w.level,
                blocks: w.blocks,
                tags: w.tags,
                colliders: &[],
                others: None,
            };
            if stack.next_damage_will_break()
                || stack.c.spin_attack_strength > 0.0 && !p.is_in_water_or_rain(&env)
            {
                return (Outcome::Fail, None);
            }
            p.start_using_item(hand);
            consume
        }
        Class::Bundle => {
            // `BundleItem.use`: the stacks come out as the use ticks
            // (`LocalPlayer`'s bundle module, `BundleItem.onUseTick`).
            p.start_using_item(hand);
            ok
        }
        Class::Spyglass => {
            w.use_sounds
                .push(UseSound::player(p.position, "minecraft:item.spyglass.use"));
            p.start_using_item(hand);
            consume
        }
        Class::Instrument => {
            let Some(instrument) = &stack.c.instrument else {
                return (Outcome::Fail, None);
            };
            p.start_using_item(hand);
            // `InstrumentItem.play`: it goes with the player.
            if let Some((event, volume)) = w.items.and_then(|i| i.instrument_sound(instrument)) {
                w.use_sounds.push(UseSound {
                    volume,
                    source: SoundSource::Records,
                    at: SoundAt::Entity {
                        id: p.entity_id,
                        position: p.position,
                    },
                    ..UseSound::player(p.position, event)
                });
            }
            if stack.c.use_duration > 0 {
                p.cooldowns
                    .add(&stack.cooldown_group(), stack.c.use_duration);
            }
            consume
        }
        Class::Throwable => {
            p.inventory.hand_mut(hand).consume(1, infinite);
            ok
        }
        Class::EnderEye => {
            let hit = pov_hit(p, w, FluidMode::None);
            if !hit.miss {
                let state = w.level.block(hit.pos[0], hit.pos[1], hit.pos[2]);
                if w.blocks.name(state) == "minecraft:end_portal_frame" {
                    return (Outcome::Pass, None);
                }
            }
            p.start_using_item(hand);
            consume
        }
        Class::FishingRod | Class::EmptyMap => ok,
        Class::Book => {
            if stack.c.writable_book {
                w.open_book_edit = Some(hand);
            }
            ok
        }
        Class::FireworkRocket => {
            if p.fall_flying() {
                ok
            } else {
                (Outcome::Pass, None)
            }
        }
        Class::KnowledgeBook => {
            // Its recipes never reach the client, so it always fails there, used up.
            p.inventory.hand_mut(hand).consume(1, infinite);
            (Outcome::Fail, None)
        }
        Class::FoodOnAStick | Class::Unknown => (Outcome::Pass, None),
        Class::PlaceOnWater => {
            // `PlaceOnWaterBlockItem.use`: `BlockItem.useOn` one block above the water
            // (or whatever) the view's ray found, missed or not.
            let hit = pov_hit(p, w, FluidMode::SourceOnly);
            let above = BlockHit {
                pos: Direction::Up.step(hit.pos),
                ..hit
            };
            let ctx = crate::place::UseOnContext::new(p, hand, above);
            (crate::place::block_item_use_on_as_placed(w, p, ctx), None)
        }
        Class::Bucket => (crate::bucket::use_bucket(p, w, hand, &stack), None),
        Class::Bottle => (fill_bottle(p, w, hand), None),
        Class::Boat | Class::SpawnEgg => {
            let fluid = match stack.c.class {
                Class::Boat => FluidMode::Any,
                _ => FluidMode::SourceOnly,
            };
            let hit = pov_hit(p, w, fluid);
            if hit.miss {
                (Outcome::Pass, None)
            } else {
                // Placing boats and mobs isn't predicted.
                ok
            }
        }
    }
}

/// `BottleItem.use`: a glass bottle at a water source becomes a water bottle. (The
/// dragon's breath is the server's: the client doesn't know whose a cloud is.)
fn fill_bottle(p: &mut LocalPlayer, w: &mut World<'_>, hand: Hand) -> Outcome {
    let hit = pov_hit(p, w, FluidMode::SourceOnly);
    if hit.miss || !w.blocks.fluid(w.get(hit.pos)).fluid.is_water() {
        return Outcome::Pass;
    }
    w.use_sounds.push(
        UseSound::player(p.position, "minecraft:item.bottle.fill").source(SoundSource::Neutral),
    );
    if let Some(items) = w.items {
        crate::use_on::filled_result(p, hand, items.water_bottle(), true);
    }
    Outcome::Success
}

/// `Item.use` itself (not an override), as `BlockItem.useOn` falls back on it for
/// a block item that is also eaten.
pub fn plain_item_use(p: &mut LocalPlayer, items: Option<&Items>, hand: Hand) -> Outcome {
    let stack = p.hand(hand).clone();
    let (result, transformed) = plain_use(p, items, hand, &stack);
    if let Some(t) = transformed {
        p.inventory.set_hand(hand, t);
    }
    result
}

/// `Item.use` itself: a consumable, an equippable that swaps, a blocking item or a
/// kinetic weapon.
fn plain_use(
    p: &mut LocalPlayer,
    items: Option<&Items>,
    hand: Hand,
    stack: &Stack,
) -> (Outcome, Option<Stack>) {
    if let Some(c) = &stack.c.consumable {
        // `Consumable.startConsuming`.
        let can = stack.c.food.is_none_or(|f| p.can_eat(f.can_always_eat));
        if !can {
            return (Outcome::Fail, None);
        }
        if c.ticks() > 0 {
            p.start_using_item(hand);
            return (Outcome::Consume, None);
        }
        // Consumed at once (`onConsume`).
        p.consumed(c, stack);
        if let Some(food) = stack.c.food {
            p.eat(food);
        }
        let infinite = p.infinite_materials();
        p.inventory.hand_mut(hand).consume(1, infinite);
        return (Outcome::Consume, None);
    }
    if let Some(e) = stack.c.equippable
        && e.swappable
    {
        return match equipment_swap(p, items, stack, e.slot) {
            Outcome::Success => swap_with_equipment_slot(p, hand, e.slot),
            refused => (refused, None),
        };
    }
    if stack.c.blocks_attacks || stack.c.spear.is_some() {
        p.start_using_item(hand);
        // `KineticWeapon.makeSound` (a blocking item is only raised).
        if !stack.c.blocks_attacks
            && let Some(event) = stack.c.spear_sound.as_ref().and_then(|s| s.event())
        {
            p.sound(PlayerSound::Use(UseSound::player(p.position, event)));
        }
        return (Outcome::Consume, None);
    }
    (Outcome::Pass, None)
}

/// Whether `Equippable.swapWithEquipmentSlot` puts `stack` in `slot`: passed over if a
/// player may not wear it, refused where what is worn is bound (but in creative) or is
/// the same.
fn equipment_swap(
    p: &LocalPlayer,
    items: Option<&Items>,
    stack: &Stack,
    slot: crate::item::EquipmentSlot,
) -> Outcome {
    let player = ruthenium_data::v26_3::registries::EntityType::Player as i32;
    if !items.is_none_or(|i| i.can_be_equipped_by(stack, player)) {
        return Outcome::Pass;
    }
    let worn = p.inventory.get(p.inventory.slot_of(slot));
    let bound = !worn.is_empty() && worn.c.prevent_armor_change;
    if bound && p.game_type() != play::CREATIVE || stack.same_item_same_components(worn) {
        return Outcome::Fail;
    }
    Outcome::Success
}

/// `Equippable.swapWithEquipmentSlot`, once [`equipment_swap`] has allowed it.
fn swap_with_equipment_slot(
    p: &mut LocalPlayer,
    hand: Hand,
    slot: crate::item::EquipmentSlot,
) -> (Outcome, Option<Stack>) {
    let creative = p.game_type() == play::CREATIVE;
    let index = p.inventory.slot_of(slot);
    let in_slot = p.inventory.get(index).clone();
    let in_hand = p.hand(hand).clone();
    // `copyAndClear`: a copy, and the original emptied.
    if in_hand.count <= 1 {
        let to_hand = if in_slot.is_empty() {
            let mut h = in_hand.clone();
            if !creative {
                h.count = 0;
            }
            h
        } else {
            in_slot.copy()
        };
        let to_equipment = in_hand.copy();
        p.inventory.set(index, to_equipment);
        return (Outcome::Success, Some(to_hand));
    }
    let mut to_equipment = in_hand.copy();
    to_equipment.count = 1;
    if !creative {
        p.inventory.hand_mut(hand).shrink(1);
    }
    p.inventory.set(index, to_equipment);
    // (One that doesn't fit is dropped, which is the server's to show.)
    let infinite = p.infinite_materials();
    p.inventory.add_stack(&mut in_slot.copy(), infinite);
    (Outcome::Success, Some(p.hand(hand).clone()))
}

/// `Player.getProjectile` for a bow or crossbow: the hands first (a crossbow also
/// takes fireworks there), then the inventory in slot order.
fn projectile(inv: &Inventory, weapon: &Stack) -> Option<usize> {
    let held = |s: &Stack| match weapon.c.class {
        Class::Crossbow => is_arrow(s) || s.c.name == "minecraft:firework_rocket",
        _ => is_arrow(s),
    };
    if held(inv.hand(Hand::Off)) {
        return Some(crate::inventory::SLOT_OFFHAND);
    }
    if held(inv.hand(Hand::Main)) {
        return Some(inv.selected as usize);
    }
    (0..crate::inventory::SIZE).find(|&i| is_arrow(inv.get(i)))
}

/// `#minecraft:arrows` as vanilla's data pack has it.
fn is_arrow(s: &Stack) -> bool {
    !s.is_empty()
        && matches!(
            s.c.name,
            "minecraft:arrow" | "minecraft:tipped_arrow" | "minecraft:spectral_arrow"
        )
}

/// `Item.getPlayerPOVHitResult`: from the eyes along the view, as far as the block
/// interaction range reaches.
pub(crate) fn pov_hit(p: &LocalPlayer, w: &World<'_>, fluid: FluidMode) -> BlockHit {
    let from = p.eye_position();
    let v = pick::view_vector(p.x_rot, p.y_rot);
    let r = p.attributes.block_interaction_range.value();
    let to = [from[0] + v[0] * r, from[1] + v[1] * r, from[2] + v[2] * r];
    let held = p.hand(Hand::Main).c.name;
    pick::clip(&w.env(), from, to, fluid, held, w.fluid_shapes)
}

#[cfg(test)]
mod tests {
    use crate::block::testing::Fixture;
    use crate::direction::Direction;
    use crate::entity::{EntityTypes, PlayerInfos};
    use crate::first_person::Destruction;
    use crate::interact::UseKeys;
    use crate::inventory::Hand;
    use crate::pick::HitResult;
    use ruthenium_prepare::exporters::EntityTypeData;
    use ruthenium_protocol::packets::play;

    /// An ender dragon (id 20) far above, its head (part 21) at \`head\` and the other
    /// parts beside it.
    fn dragon(f: &mut Fixture, head: [f64; 3]) {
        let types = EntityTypes::new(&[EntityTypeData {
            id: 0,
            key: "minecraft:ender_dragon".into(),
            width: 16.0,
            height: 8.0,
            eye_height: 6.8,
            fixed: false,
            update_interval: 3,
            classes: ["EnderDragon", "Mob", "LivingEntity", "Entity"]
                .map(str::to_owned)
                .to_vec(),
            fields: Vec::new(),
            baby: None,
            passenger_points: vec![[0.0, 8.0, 0.0]],
            vehicle_points: vec![[0.0; 3]],
            attributes: Vec::new(),
        }]);
        let add = play::AddEntity {
            entity_id: 20,
            uuid: 20,
            entity_type: 0,
            position: [0.5, 40.0, 0.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        };
        f.entities.add(&add, &types, &PlayerInfos::default());
        let mut parts = [[0.5, 30.0, 0.5]; 8];
        parts[0] = head;
        f.entities.place_dragon_parts(20, parts);
    }

    /// What the main hand takes a use for, looking at nothing: the Saturation module's
    /// Held Food eats from the off hand only when it does not.
    #[test]
    fn the_main_hand_takes_a_use_when_its_item_would() {
        use super::saturation_main_hand_takes_use as takes;
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.player.food = 20;
        assert!(!takes(&f.player, Some(f.items())), "nothing held");
        // A bow with nothing to shoot, then with arrows in the other hand.
        f.hold(Hand::Main, "minecraft:bow", 1);
        assert!(!takes(&f.player, Some(f.items())));
        f.hold(Hand::Off, "minecraft:arrow", 5);
        assert!(takes(&f.player, Some(f.items())));
        f.hold(Hand::Off, "minecraft:bread", 5);
        for (item, uses) in [
            ("minecraft:shield", true),
            ("minecraft:ender_pearl", true),
            ("minecraft:potion", true),
            ("minecraft:spyglass", true),
            // Full: an apple is not eaten, a golden one always is.
            ("minecraft:apple", false),
            ("minecraft:golden_apple", true),
            // Only where it is aimed.
            ("minecraft:water_bucket", false),
            ("minecraft:stone", false),
            ("minecraft:wheat_seeds", false),
        ] {
            f.hold(Hand::Main, item, 1);
            assert_eq!(takes(&f.player, Some(f.items())), uses, "{item}");
        }
        // Not a player's to wear.
        f.hold(Hand::Main, "minecraft:saddle", 1);
        assert!(!takes(&f.player, Some(f.items())));
        f.player.food = 10;
        f.hold(Hand::Main, "minecraft:apple", 1);
        assert!(takes(&f.player, Some(f.items())));
        // A helmet goes on, unless the same one is worn.
        f.hold(Hand::Main, "minecraft:iron_helmet", 1);
        assert!(takes(&f.player, Some(f.items())));
        let head = f.player.inventory.slot_of(crate::item::EquipmentSlot::Head);
        let worn = f.stack("minecraft:iron_helmet", 1);
        f.player.inventory.set(head, worn);
        assert!(!takes(&f.player, Some(f.items())));
        // A spectator uses nothing.
        f.hold(Hand::Main, "minecraft:shield", 1);
        f.player.set_game_type(play::SPECTATOR);
        assert!(!takes(&f.player, Some(f.items())));
    }

    /// How many of an item the player holds in all.
    fn count_of(f: &Fixture, name: &str) -> i32 {
        (0..crate::inventory::SIZE)
            .map(|i| f.player.inventory.get(i))
            .filter(|s| s.c.name == name)
            .map(|s| s.count)
            .sum()
    }

    /// One of a stack drunk: what it leaves is the server's to hand out
    /// (`handleExtraItemsCreatedOnUse` does nothing on the client). The last of them
    /// leaves it in the hand.
    #[test]
    fn a_stack_used_leaves_no_remainder_the_server_did_not_give() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.hold(Hand::Main, "minecraft:honey_bottle", 2);
        let bottles = f.stack("minecraft:glass_bottle", 5);
        f.player.inventory.set(20, bottles);
        let drink = |f: &mut Fixture| {
            let before = f.player.hand(Hand::Main).copy();
            f.player.inventory.hand_mut(Hand::Main).consume(1, false);
            f.player.after_use(Hand::Main, &before);
        };
        drink(&mut f);
        assert_eq!(count_of(&f, "minecraft:honey_bottle"), 1);
        assert_eq!(count_of(&f, "minecraft:glass_bottle"), 5);
        drink(&mut f);
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:glass_bottle");
        assert_eq!(count_of(&f, "minecraft:glass_bottle"), 6);
    }

    /// `Equippable.swapWithEquipmentSlot`: what a player may not wear is passed over, a
    /// worn item that is bound stays (but in creative), and nothing moves.
    #[test]
    fn only_what_a_player_may_wear_goes_on_and_bound_armour_stays() {
        use super::{Outcome, stack_use};
        use crate::item::EquipmentSlot;
        let Some(mut f) = Fixture::new() else {
            return;
        };
        for name in [
            "minecraft:saddle",
            "minecraft:diamond_horse_armor",
            "minecraft:white_carpet",
        ] {
            f.hold(Hand::Main, name, 1);
            let before = f.player.inventory.clone();
            let mut p = std::mem::take(&mut f.player);
            let mut w = f.world();
            let result = stack_use(&mut p, &mut w, Hand::Main);
            drop(w);
            f.player = p;
            assert_eq!(result, Outcome::Pass, "{name}");
            assert_eq!(f.player.inventory, before, "{name}");
        }
        let head = f.player.inventory.slot_of(EquipmentSlot::Head);
        let mut bound = f.stack("minecraft:iron_helmet", 1);
        std::sync::Arc::make_mut(&mut bound.c).prevent_armor_change = true;
        let wear = |f: &mut Fixture| {
            let mut p = std::mem::take(&mut f.player);
            let mut w = f.world();
            let result = stack_use(&mut p, &mut w, Hand::Main);
            drop(w);
            f.player = p;
            result
        };
        f.player.inventory.set(head, bound);
        f.hold(Hand::Main, "minecraft:diamond_helmet", 1);
        assert_eq!(wear(&mut f), Outcome::Fail);
        assert_eq!(f.player.inventory.get(head).c.name, "minecraft:iron_helmet");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:diamond_helmet");
        f.player.set_game_type(play::CREATIVE);
        assert_eq!(wear(&mut f), Outcome::Success);
        assert_eq!(
            f.player.inventory.get(head).c.name,
            "minecraft:diamond_helmet"
        );
    }

    /// Hitting a dragon's part sends the attack for the part, by its own id; the part
    /// takes no hit on the client (\`hurtClient\`), so a sprinting hit at full strength
    /// keeps its sprint and speed.
    #[test]
    fn an_attack_on_a_dragon_part_goes_to_the_part() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        dragon(&mut f, [0.5, -59.0, 2.5]);
        f.player.attack_strength_ticker = 100;
        f.player.sprinting = true;
        f.player.delta = [0.0, 0.0, 0.2];
        let hit = HitResult::Entity {
            id: 21,
            location: [0.5, -58.5, 2.0],
        };
        let keys = UseKeys {
            attack_down: true,
            attack_clicks: 1,
            ..UseKeys::default()
        };
        let out = f.keys_on(hit, keys);
        assert!(out.contains(&play::attack(21)), "{out:?}");
        assert!(!out.contains(&play::attack(20)));
        assert_eq!(f.player.attack_strength_ticker, 0);
        assert!(f.player.sprinting);
        assert_eq!(f.player.delta, [0.0, 0.0, 0.2]);
        // A part the level doesn't have (its dragon gone) is nothing to attack.
        f.entities.remove(20);
        let out = f.keys_on(hit, keys);
        assert!(!out.iter().any(|p| *p == play::attack(21)));
    }

    /// Using a hand on a part sends the interaction for the part, where it was met
    /// from the part's own position; nothing on the client takes it, so both hands
    /// try. Out of reach, nothing is sent.
    #[test]
    fn a_use_on_a_dragon_part_goes_to_the_part() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        let head = [0.5, -59.0, 2.5];
        dragon(&mut f, head);
        let location = [0.7, -58.5, 2.0];
        let rel = [0, 1, 2].map(|i| location[i] - head[i]);
        let keys = UseKeys {
            use_clicks: 1,
            ..UseKeys::default()
        };
        let out = f.keys_on(HitResult::Entity { id: 23, location }, keys);
        assert!(out.is_empty(), "{out:?}");
        let out = f.keys_on(HitResult::Entity { id: 21, location }, keys);
        for hand in Hand::BOTH {
            assert!(
                out.contains(&play::interact(21, hand.id(), rel, false)),
                "{out:?}"
            );
        }
        // Beyond the entity interaction range (3 from the eyes to the box).
        dragon(&mut f, [0.5, -59.0, 6.5]);
        let far = [0.5, -58.5, 6.0];
        let rel = [0, 1, 2].map(|i| far[i] - [0.5, -59.0, 6.5][i]);
        let out = f.keys_on(
            HitResult::Entity {
                id: 21,
                location: far,
            },
            keys,
        );
        for hand in Hand::BOTH {
            assert!(
                !out.contains(&play::interact(21, hand.id(), rel, false)),
                "{out:?}"
            );
        }
    }

    /// The drop key takes one item (Ctrl: the stack) from the selected slot, after the
    /// held slot goes out, and swings the hand when something was there; an empty
    /// hand still sends it, without a swing; a spectator's presses do nothing.
    #[test]
    fn the_drop_key_drops_from_the_selected_slot() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        let miss = HitResult::Block(crate::pick::BlockHit::miss([0.0; 3], Direction::Up, [0; 3]));
        let drop_one = play::player_action(play::ACTION_DROP_ITEM, [0; 3], play::DOWN, 0);
        let drop_all = play::player_action(play::ACTION_DROP_ALL_ITEMS, [0; 3], play::DOWN, 0);
        f.player.inventory.selected = 2;
        f.hold(Hand::Main, "minecraft:dirt", 5);
        let drop = |control_down| UseKeys {
            drop_clicks: 1,
            control_down,
            ..UseKeys::default()
        };
        let out = f.keys_on(miss, drop(false));
        assert_eq!(out, [play::set_carried_item(2), drop_one.clone()]);
        assert_eq!(f.player.inventory.items[2].count, 4);
        // (The swing shows from its second tick.)
        f.player.first_person.tick_swing();
        f.player.first_person.tick_swing();
        assert!(f.player.first_person.swinging());
        let out = f.keys_on(miss, drop(true));
        assert_eq!(out, [drop_all]);
        assert!(f.player.inventory.items[2].is_empty());
        // Nothing in the hand: the drop goes out all the same, with no swing.
        let mut empty = Fixture::new().unwrap();
        let out = empty.keys_on(miss, drop(false));
        assert_eq!(out, [drop_one]);
        empty.player.first_person.tick_swing();
        empty.player.first_person.tick_swing();
        assert!(!empty.player.first_person.swinging());
        // Two presses in a tick, two drops.
        f.hold(Hand::Main, "minecraft:dirt", 5);
        let keys = UseKeys {
            drop_clicks: 2,
            ..UseKeys::default()
        };
        assert_eq!(f.keys_on(miss, keys).len(), 2);
        assert_eq!(f.player.inventory.items[2].count, 3);
        // A spectator.
        f.player.spectator = true;
        assert!(f.keys_on(miss, drop(true)).is_empty());
        assert_eq!(f.player.inventory.items[2].count, 3);
    }

    /// Pick block sends the block or the entity under the crosshair (a dragon's part by
    /// its own id), with its data while Ctrl is held, and nothing for a miss; the server
    /// moves the slot, so nothing changes here. A spectator sends it too.
    #[test]
    fn pick_block_asks_for_the_block_or_the_entity() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        let pick = |control_down| UseKeys {
            pick_clicks: 1,
            control_down,
            ..UseKeys::default()
        };
        let miss = HitResult::Block(crate::pick::BlockHit::miss([0.0; 3], Direction::Up, [0; 3]));
        assert!(f.keys_on(miss, pick(true)).is_empty());
        let block = HitResult::Block(crate::pick::BlockHit {
            location: [3.5, -60.0, 1.5],
            direction: Direction::Up,
            pos: [3, -61, 1],
            inside: false,
            miss: false,
            world_border: false,
        });
        f.player.inventory.selected = 4;
        assert_eq!(
            f.keys_on(block, pick(false)),
            [play::pick_item_from_block([3, -61, 1], false)]
        );
        assert_eq!(
            f.keys_on(block, pick(true)),
            [play::pick_item_from_block([3, -61, 1], true)]
        );
        assert_eq!(f.player.inventory.selected, 4);
        assert_eq!(f.game_mode.carried_index, 0);
        dragon(&mut f, [0.5, -59.0, 2.5]);
        let part = HitResult::Entity {
            id: 21,
            location: [0.5, -58.5, 2.0],
        };
        assert_eq!(
            f.keys_on(part, pick(false)),
            [play::pick_item_from_entity(21, false)]
        );
        f.player.spectator = true;
        assert_eq!(
            f.keys_on(block, pick(false)),
            [play::pick_item_from_block([3, -61, 1], false)]
        );
    }

    /// A tick with every hand key pressed sends in `handleKeybinds`' order: swap hands,
    /// the held slot and the drops, the attack and its punch, the use, then pick block,
    /// here all on a dragon's part.
    #[test]
    fn the_hand_keys_go_out_in_vanillas_order() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        dragon(&mut f, [0.5, -59.0, 2.5]);
        f.player.attack_strength_ticker = 100;
        f.player.inventory.selected = 1;
        f.hold(Hand::Main, "minecraft:dirt", 5);
        let hit = HitResult::Entity {
            id: 21,
            location: [0.5, -58.5, 2.0],
        };
        let keys = UseKeys {
            swap_clicks: 1,
            drop_clicks: 2,
            attack_clicks: 1,
            use_clicks: 1,
            pick_clicks: 1,
            ..UseKeys::default()
        };
        let out = f.keys_on(hit, keys);
        let drop_one = play::player_action(play::ACTION_DROP_ITEM, [0; 3], play::DOWN, 0);
        let swap = play::player_action(play::ACTION_SWAP_ITEM_WITH_OFFHAND, [0; 3], play::DOWN, 0);
        assert_eq!(
            out[..6],
            [
                swap,
                play::set_carried_item(1),
                drop_one.clone(),
                drop_one,
                play::attack(21),
                play::punch(),
            ],
            "{out:02x?}"
        );
        let (uses, last) = out[6..].split_at(out.len() - 7);
        // (Each hand's interaction, then its item's use.)
        let interact = play::interact(21, Hand::Main.id(), [0.0, 0.5, -0.5], false)[0];
        let use_item = play::use_item(0, 0, 0.0, 0.0)[0];
        assert!(
            !uses.is_empty() && uses.iter().all(|p| p[0] == interact || p[0] == use_item),
            "{out:02x?}"
        );
        assert_eq!(last, [play::pick_item_from_entity(21, false)]);
        assert_eq!(f.player.inventory.items[1].count, 3);
    }

    /// A block the server puts back cracks again while the player keeps breaking it,
    /// as vanilla's does: the cracks follow `destroyBlockProgress`, which
    /// `continueDestroyBlock` calls on the same block whether or not `isDestroying`
    /// (false once the client broke the block).
    #[test]
    fn a_block_put_back_cracks_again() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        let pos = [0, -60, 2];
        f.set(pos, "minecraft:dirt");
        let blocks = f.blocks();
        let mut cracks = Destruction::default();
        let mut stages = Vec::new();
        let mut tick = |f: &mut Fixture, clicks: u32, game_time: i64| {
            f.attack_face(pos, Direction::North, clicks);
            if let Some((at, stage)) = f.game_mode.cracks.take() {
                cracks.set(f.player.entity_id, at, stage, game_time);
            }
            let mut out = Vec::new();
            cracks.stages(&mut out);
            out.first().map(|&(_, s)| s)
        };
        // The click starts breaking; the server refuses (spawn protection: only the
        // acknowledgement; a protection plugin also sends the block, unchanged).
        stages.push(tick(&mut f, 1, 0));
        f.predictions
            .server_block(&mut f.level, pos, Fixture::state("minecraft:dirt"));
        f.predictions
            .acknowledge(1, &mut f.level, blocks, &mut f.player);
        // Dirt by hand: a fifteenth a tick, broken (predicted) on the fifteenth.
        for t in 1..15 {
            stages.push(tick(&mut f, 0, t));
        }
        assert_eq!(f.get(pos), "minecraft:air");
        assert!(!f.game_mode.is_destroying);
        let first: Vec<_> = (0..10).map(|s| Some(s as u8)).collect();
        // Stages 0 to 9 over the fifteen ticks, then none once broken.
        assert_eq!(stages.iter().filter(|s| s.is_some()).count(), 14);
        assert!(first.iter().all(|s| stages.contains(s)));
        assert_eq!(stages.last(), Some(&None));
        // The server refuses the break: its acknowledgement puts the block back.
        f.predictions
            .acknowledge(2, &mut f.level, blocks, &mut f.player);
        assert_eq!(f.get(pos), "minecraft:dirt");
        // Five ticks' delay, then breaking goes on from nothing, with cracks though
        // `isDestroying` is false.
        stages.clear();
        for t in 15..30 {
            stages.push(tick(&mut f, 0, t));
        }
        assert!(!f.game_mode.is_destroying);
        assert_eq!(&stages[..5], &[None; 5]);
        assert_eq!(
            &stages[5..10],
            &[Some(0), Some(1), Some(2), Some(2), Some(3)]
        );
        // Letting go while not `isDestroying` sends nothing and leaves the cracks, as
        // vanilla's `stopDestroyBlock` does (they go after 400 ticks without news).
        let mut out = Vec::new();
        f.game_mode.stop_destroy_block(&mut f.player, &mut out);
        assert!(out.is_empty() && f.game_mode.cracks.is_none());
    }

    /// Turning to another block while breaking takes the cracks off the first: breaking
    /// starts on the new one at no progress (stage -1, `MultiPlayerGameMode.java:204`).
    #[test]
    fn another_block_takes_the_cracks_off_the_first() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        let (first, second) = ([0, -60, 2], [1, -60, 2]);
        f.set(first, "minecraft:dirt");
        f.set(second, "minecraft:dirt");
        f.attack_face(first, Direction::North, 1);
        f.attack_face(first, Direction::North, 0);
        assert_eq!(f.game_mode.cracks, Some((first, 1)));
        f.attack_face(second, Direction::North, 0);
        assert_eq!(f.game_mode.cracks, Some((second, -1)));
        f.attack_face(second, Direction::North, 0);
        assert_eq!(f.game_mode.cracks, Some((second, 0)));
    }

    /// Letting go of a block being broken takes its cracks away.
    #[test]
    fn letting_go_takes_the_cracks_away() {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        f.floor();
        f.player.on_ground = true;
        let pos = [0, -60, 2];
        f.set(pos, "minecraft:dirt");
        f.attack_face(pos, Direction::North, 1);
        f.attack_face(pos, Direction::North, 0);
        assert_eq!(f.game_mode.cracks, Some((pos, 1)));
        let mut out = Vec::new();
        f.game_mode.stop_destroy_block(&mut f.player, &mut out);
        assert_eq!(out.len(), 1, "abort_destroy_block");
        assert_eq!(f.game_mode.cracks, Some((pos, -1)));
    }
}
