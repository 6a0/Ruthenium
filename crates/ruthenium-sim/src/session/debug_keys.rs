//! The debug keys' work on the game thread (`KeyboardHandler.handleDebugKeys`): the
//! chat's "[Debug]:" lines (`debugFeedback`, `debugWarningComponent`), clearing the
//! chat (F3 + D), copying the player's place as a command (F3 + C), copying what the
//! crosshair is on as a command that makes it again (F3 + I, `copyRecreateCommand`,
//! asking the server for its data with `DebugQueryHandler`), and switching to
//! spectator and back (F3 + N).
//!
//! The main thread decides which keys were pressed and whether each was a debug action
//! (it knows whether there is a player and whether the server reduces debug info); the
//! game thread does what needs the level. What is copied comes back as
//! [`SessionEvent::DebugClipboard`].

use ruthenium_data::v26_3::BlockState;
use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::packets::play;

use super::{Game, Session, SessionEvent, World, frame_hit, lock};
use crate::item_name::translation;
use crate::pick::HitResult;
use crate::player::Env;
use crate::tooltip;

/// What a debug key asks of the game thread.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugAction {
    /// A line for the chat, made with [`debug_feedback`] or [`debug_warning`]
    /// (`showDebugChat`).
    Say(Tag),
    /// F3 + D: the chat cleared (`clearMessages(false)`).
    ClearChat,
    /// F3 + C: `/execute in <dimension> run tp @s x y z yaw pitch` to the clipboard.
    CopyLocation,
    /// F3 + I: a `/setblock` or `/summon` that makes again what the crosshair is on;
    /// with Shift held (`shift`), with the client's data rather than the server's.
    CopyRecreateCommand { shift: bool },
    /// F3 + N: to spectator, or back to the game mode before it.
    Spectate,
}

/// `decorateDebugComponent`: "[Debug]:" in bold, in `colour`, a space, then `text`.
fn decorated(colour: &str, text: Tag) -> Tag {
    let prefix = tooltip::flagged(
        tooltip::coloured(translation("debug.prefix", Vec::new()), colour),
        "bold",
    );
    let mut line = Compound::new();
    line.put("text", Tag::String(String::new()));
    line.put(
        "extra",
        Tag::List(vec![prefix, Tag::String(" ".into()), text]),
    );
    Tag::Compound(line)
}

/// `debugFeedbackComponent`: the line, with "[Debug]:" in bold yellow before it.
pub fn debug_feedback(text: Tag) -> Tag {
    decorated("yellow", text)
}

/// `debugWarningComponent`: the line, with "[Debug]:" in bold red before it.
pub fn debug_warning(text: Tag) -> Tag {
    decorated("red", text)
}

/// `debugFeedbackTranslated`: the translated line `key`.
pub fn debug_translated(key: &str) -> Tag {
    debug_feedback(translation(key, Vec::new()))
}

/// `Component.translatable(key, args...)` with the arguments as text, for the client
/// crate's lines.
pub fn debug_translation(key: &str, args: Vec<Tag>) -> Tag {
    translation(key, args)
}

/// `String.format(Locale.ROOT, "%.2f", v)`.
fn fixed2(v: f64) -> String {
    crate::command::fixed2(v)
}

/// `copyCreateBlockCommand`: `/setblock x y z <state>`, the state as
/// `BlockStateParser.serialize` writes it, then the block entity's tag (`toString`) if
/// there is one.
pub fn setblock_command(state: u32, pos: [i32; 3], tag: Option<&Tag>) -> String {
    let mut description =
        BlockState::from_id(state).map_or_else(|| "minecraft:air".to_owned(), |s| s.to_string());
    if let Some(tag) = tag {
        description.push_str(&ruthenium_protocol::snbt::compact(tag));
    }
    format!("/setblock {} {} {} {description}", pos[0], pos[1], pos[2])
}

/// `copyCreateEntityCommand`: `/summon <type> x y z`, then the entity's tag without
/// its `UUID` and `Pos` as the chat shows it (`NbtUtils.toPrettyComponent`) if there
/// is one.
pub fn summon_command(kind: &str, pos: [f64; 3], tag: Option<&Tag>) -> String {
    let at = format!("{} {} {}", fixed2(pos[0]), fixed2(pos[1]), fixed2(pos[2]));
    match tag {
        Some(tag) => {
            let snbt = ruthenium_protocol::snbt::pretty_without(tag, &["UUID", "Pos"]);
            format!("/summon {kind} {at} {snbt}")
        }
        None => format!("/summon {kind} {at}"),
    }
}

/// F3 + C's command: `/execute in <dimension> run tp @s x y z yaw pitch`, each number
/// with two decimals.
pub fn location_command(dimension: &str, pos: [f64; 3], y_rot: f32, x_rot: f32) -> String {
    format!(
        "/execute in {dimension} run tp @s {} {} {} {} {}",
        fixed2(pos[0]),
        fixed2(pos[1]),
        fixed2(pos[2]),
        fixed2(f64::from(y_rot)),
        fixed2(f64::from(x_rot)),
    )
}

/// `Date.toString()` of an ISO 8601 time (`2026-09-15T11:20:48+00:00`), in UTC:
/// `Tue Sep 15 11:20:48 UTC 2026`. (Vanilla's is in the JVM's time zone.)
fn java_date_utc(iso: &str) -> String {
    let num = |range: std::ops::Range<usize>| iso.get(range).and_then(|s| s.parse::<i64>().ok());
    let (Some(year), Some(month), Some(day)) = (num(0..4), num(5..7), num(8..10)) else {
        return iso.to_owned();
    };
    let time = iso.get(11..19).unwrap_or("00:00:00");
    // Days since 1970-01-01 (Howard Hinnant's `days_from_civil`); 1970-01-01 was a
    // Thursday.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {} {day:02} {time} UTC {year}",
        WEEKDAYS[days.rem_euclid(7) as usize],
        MONTHS[(month as usize).clamp(1, 12) - 1]
    )
}

/// F3 + V's lines under its header (`VersionCommand.dumpVersion`): the client's own
/// version, each line as the chat shows it without the "[Debug]:" prefix.
pub fn version_lines() -> Vec<Tag> {
    use ruthenium_data::v26_3::version;
    let line = |key: &str, args: Vec<String>| {
        translation(key, args.into_iter().map(Tag::String).collect())
    };
    let (resource, data) = (version::RESOURCE_PACK_VERSION, version::DATA_PACK_VERSION);
    vec![
        line("commands.version.id", vec![version::ID.into()]),
        line("commands.version.name", vec![version::NAME.into()]),
        line(
            "commands.version.data",
            vec![version::WORLD_VERSION.to_string()],
        ),
        line("commands.version.series", vec![version::SERIES.into()]),
        line(
            "commands.version.protocol",
            vec![
                version::PROTOCOL_VERSION.to_string(),
                format!("0x{:x}", version::PROTOCOL_VERSION),
            ],
        ),
        line(
            "commands.version.build_time",
            vec![java_date_utc(version::BUILD_TIME)],
        ),
        line(
            "commands.version.pack.resource",
            vec![format!("{}.{}", resource.0, resource.1)],
        ),
        line(
            "commands.version.pack.data",
            vec![format!("{}.{}", data.0, data.1)],
        ),
        translation(
            if version::STABLE {
                "commands.version.stable.yes"
            } else {
                "commands.version.stable.no"
            },
            Vec::new(),
        ),
    ]
}

/// What an F3 + I asked of the server waits to make (`DebugQueryHandler`'s callback).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Waiting {
    Block { state: u32, pos: [i32; 3] },
    Entity { kind: &'static str, pos: [f64; 3] },
}

/// `DebugQueryHandler`: the last query's transaction id (one more each query, from 0)
/// and what its answer makes; an older query's answer is dropped.
#[derive(Debug)]
pub(super) struct DebugQueries {
    transaction_id: i32,
    waiting: Option<Waiting>,
}

impl Default for DebugQueries {
    fn default() -> DebugQueries {
        DebugQueries {
            transaction_id: -1,
            waiting: None,
        }
    }
}

impl DebugQueries {
    /// `startTransaction`: the new query's id.
    pub(super) fn start(&mut self, waiting: Waiting) -> i32 {
        self.waiting = Some(waiting);
        self.transaction_id += 1;
        self.transaction_id
    }

    /// `handleResponse`: what the answer to `transaction_id` makes, if it is the
    /// query waiting.
    fn answer(&mut self, transaction_id: i32) -> Option<Waiting> {
        if transaction_id == self.transaction_id {
            self.waiting.take()
        } else {
            None
        }
    }
}

/// A query for a pig at (1, 2, 3), for the session's tests.
#[cfg(test)]
pub(super) fn tests_waiting_entity() -> Waiting {
    Waiting::Entity {
        kind: "minecraft:pig",
        pos: [1.0, 2.0, 3.0],
    }
}

/// `Permissions.COMMANDS_GAMEMASTER` (`GameModeCommand.PERMISSION_CHECK` too).
const GAMEMASTER: i32 = 2;

impl Session {
    /// A debug key's work for the game thread, done with the frame's input.
    pub fn debug_key(&self, action: DebugAction) {
        lock(&self.input).debug_actions.push(action);
    }
}

impl Game {
    /// The frame's debug keys, in order.
    pub(super) fn debug_input(&mut self, actions: &[DebugAction]) {
        for action in actions {
            match action {
                DebugAction::Say(line) => self.debug_say(line.clone()),
                DebugAction::ClearChat => self.hud_text.clear_messages(self.hud.ticks()),
                DebugAction::CopyLocation => self.debug_copy_location(),
                DebugAction::CopyRecreateCommand { shift } => self.debug_copy_recreate(*shift),
                DebugAction::Spectate => self.debug_spectate(),
            }
        }
    }

    /// `showDebugChat`: the client's own line in the chat.
    fn debug_say(&mut self, line: Tag) {
        self.hud_text.client_message(self.hud.ticks(), line);
    }

    /// `setClipboard` (nothing for an empty text).
    fn debug_clipboard(&self, text: String) {
        if !text.is_empty() {
            self.report(SessionEvent::DebugClipboard(text));
        }
    }

    /// F3 + C, with a player and debug info not reduced.
    fn debug_copy_location(&mut self) {
        let Some(w) = &self.world else { return };
        if self.reduced_debug_info {
            return;
        }
        let p = &w.player;
        let command = location_command(&w.dimension, p.position, p.y_rot, p.x_rot);
        self.debug_say(debug_translated("debug.copy_location.message"));
        self.debug_clipboard(command);
    }

    /// F3 + N (`keyDebugSpectate`): without the gamemaster's permission, the chat says
    /// so; else the server is asked for spectator, or, from spectator, for the game mode
    /// before it (creative when there was none).
    fn debug_spectate(&mut self) {
        let Some(w) = &self.world else {
            self.debug_say(debug_translated("debug.creative_spectator.error"));
            return;
        };
        if w.player.permission_level < GAMEMASTER {
            self.debug_say(debug_translated("debug.creative_spectator.error"));
        } else if w.player.game_type() != play::SPECTATOR {
            self.connection
                .send(play::change_game_mode(play::SPECTATOR));
        } else {
            let back = w.player.previous_game_type.unwrap_or(play::CREATIVE);
            self.connection.send(play::change_game_mode(back));
        }
    }

    /// F3 + I (`copyRecreateCommand`), with a player and debug info not reduced: what
    /// the crosshair is on. With the gamemaster's permission its data goes in too, asked
    /// of the server, or, with Shift held, what the client has of it; without, none.
    fn debug_copy_recreate(&mut self, shift: bool) {
        if self.reduced_debug_info {
            return;
        }
        let Some(w) = &self.world else { return };
        let Some(hit) = self.debug_hit(w) else { return };
        let add_data = w.player.permission_level >= GAMEMASTER;
        let pull = !shift;
        match hit {
            HitResult::Block(b) => {
                let state = w.level.block(b.pos[0], b.pos[1], b.pos[2]);
                if add_data && pull {
                    let id = self
                        .debug_queries
                        .start(Waiting::Block { state, pos: b.pos });
                    self.connection
                        .send(play::block_entity_tag_query(id, b.pos));
                } else {
                    let tag = add_data.then(|| client_block_entity(w, b.pos)).flatten();
                    self.debug_clipboard(setblock_command(state, b.pos, tag.as_ref()));
                    self.debug_say(debug_translated("debug.inspect.client.block"));
                }
            }
            HitResult::Entity { id, .. } => {
                let Some(entity) = w.entities.entity_or_part(id) else {
                    return;
                };
                let kind = match &entity {
                    crate::entity::Touched::Entity(e) => u32::try_from(e.entity_type)
                        .ok()
                        .and_then(EntityType::from_id)
                        .map_or("minecraft:pig", EntityType::name),
                    // (`EnderDragonPart` is of its dragon's type.)
                    crate::entity::Touched::DragonPart(_) => EntityType::EnderDragon.name(),
                };
                let pos = entity.position();
                if add_data && pull {
                    let query = self.debug_queries.start(Waiting::Entity { kind, pos });
                    self.connection.send(play::entity_tag_query(query, id));
                } else {
                    // (What the client keeps of an entity is not what `saveWithoutId`
                    // writes: with Shift held, the command comes without data.)
                    self.debug_clipboard(summon_command(kind, pos, None));
                    self.debug_say(debug_translated("debug.inspect.client.entity"));
                }
            }
        }
    }

    /// `Minecraft.hitResult`: what the crosshair is on, as the frame sees it; none for
    /// a miss (`HitResult.Type.MISS` copies nothing).
    pub(super) fn debug_hit(&self, w: &World) -> Option<HitResult> {
        let physics = self.physics.as_ref()?;
        if !w.loaded || !w.player.is_alive() {
            return None;
        }
        let env = Env {
            level: &w.level,
            blocks: &physics.blocks,
            tags: &self.tags,
            colliders: &[],
            others: None,
        };
        let partial = self.clock.partial_tick();
        let hit = frame_hit(&env, &w.entities, &self.players, &w.player, partial);
        (!hit.is_miss()).then_some(hit)
    }

    /// `handleTagQueryPacket`: the answer to the query waiting makes its command, with
    /// the server's data, and the chat says so; any other answer is dropped.
    pub(super) fn debug_tag_query(&mut self, transaction_id: i32, tag: Option<Tag>) {
        match self.debug_queries.answer(transaction_id) {
            Some(Waiting::Block { state, pos }) => {
                self.debug_clipboard(setblock_command(state, pos, tag.as_ref()));
                self.debug_say(debug_translated("debug.inspect.server.block"));
            }
            Some(Waiting::Entity { kind, pos }) => {
                self.debug_clipboard(summon_command(kind, pos, tag.as_ref()));
                self.debug_say(debug_translated("debug.inspect.server.entity"));
            }
            None => {}
        }
    }
}

/// What the client keeps of the block entity at `pos`, for vanilla's
/// `saveWithoutMetadata` of the client's block entity: the data the server sent for
/// drawing it, with its `components` (empty when it sent none, as `saveWithoutMetadata`
/// always writes them). A block entity that saves more than it is sent (a container's
/// empty `Items`, say) is not made up.
fn client_block_entity(w: &World, pos: [i32; 3]) -> Option<Tag> {
    let column = w.level.column(pos[0] >> 4, pos[2] >> 4)?;
    let record = column.block_entities().iter().find(|r| r.pos == pos)?;
    let mut tag = match record.tag.as_deref() {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    if tag.get("components").is_none() {
        tag.put("components", Tag::Compound(Compound::new()));
    }
    Some(Tag::Compound(tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_the_debug_prefix() {
        let Tag::Compound(line) = debug_translated("debug.reload_chunks.message") else {
            panic!("a compound");
        };
        let Some(Tag::List(extra)) = line.get("extra") else {
            panic!("its parts");
        };
        let prefix = extra[0].as_compound().unwrap();
        assert_eq!(prefix.string("translate"), Some("debug.prefix"));
        assert_eq!(prefix.string("color"), Some("yellow"));
        assert_eq!(prefix.get("bold"), Some(&Tag::Byte(1)));
        assert_eq!(extra[1], Tag::String(" ".into()));
        assert_eq!(
            extra[2].as_compound().unwrap().string("translate"),
            Some("debug.reload_chunks.message")
        );
        // A warning's prefix is red.
        let Tag::Compound(warning) = debug_warning(Tag::String("x".into())) else {
            panic!("a compound");
        };
        let Some(Tag::List(extra)) = warning.get("extra") else {
            panic!("its parts");
        };
        assert_eq!(extra[0].as_compound().unwrap().string("color"), Some("red"));
    }

    #[test]
    fn commands_are_written_as_vanillas() {
        assert_eq!(
            location_command("minecraft:the_nether", [0.125, 64.5, -3.125], -90.0, 12.345),
            "/execute in minecraft:the_nether run tp @s 0.13 64.50 -3.13 -90.00 12.35"
        );
        let chest = ruthenium_data::v26_3::registries::Block::Chest;
        let state = chest.info().default_state;
        let mut tag = Compound::new();
        tag.put("Lock", Tag::String("key".into()));
        tag.put("Items", Tag::List(Vec::new()));
        assert_eq!(
            setblock_command(state, [3, -60, 7], Some(&Tag::Compound(tag))),
            format!(
                "/setblock 3 -60 7 {}{{Items:[],Lock:\"key\"}}",
                BlockState::from_id(state).unwrap()
            )
        );
        assert!(
            setblock_command(state, [0, 0, 0], None)
                .starts_with("/setblock 0 0 0 minecraft:chest[facing=north,")
        );
        assert_eq!(
            summon_command("minecraft:pig", [0.5, 70.0, -0.005], None),
            "/summon minecraft:pig 0.50 70.00 -0.01"
        );
        let mut tag = Compound::new();
        tag.put("UUID", Tag::IntArray(vec![1, 2, 3, 4]));
        tag.put("Pos", Tag::List(vec![Tag::Double(0.0)]));
        tag.put("Health", Tag::Float(10.0));
        assert_eq!(
            summon_command("minecraft:pig", [1.0, 2.0, 3.0], Some(&Tag::Compound(tag))),
            "/summon minecraft:pig 1.00 2.00 3.00 {Health: 10.0f}"
        );
    }

    #[test]
    fn the_version_is_the_clients() {
        assert_eq!(
            java_date_utc("2026-09-15T11:20:48+00:00"),
            "Tue Sep 15 11:20:48 UTC 2026"
        );
        assert_eq!(
            java_date_utc("2000-02-29T00:00:00+00:00"),
            "Tue Feb 29 00:00:00 UTC 2000"
        );
        assert_eq!(
            java_date_utc("1970-01-01T00:00:00+00:00"),
            "Thu Jan 01 00:00:00 UTC 1970"
        );
        let lines = version_lines();
        let said: Vec<(String, Vec<Tag>)> = lines
            .iter()
            .map(|l| {
                let c = l.as_compound().unwrap();
                (
                    c.string("translate").unwrap().to_owned(),
                    c.list("with").to_vec(),
                )
            })
            .collect();
        let s = |v: &str| Tag::String(v.into());
        assert_eq!(said[0], ("commands.version.id".into(), vec![s("26.3")]));
        assert_eq!(said[2], ("commands.version.data".into(), vec![s("5023")]));
        assert_eq!(said[3], ("commands.version.series".into(), vec![s("main")]));
        assert_eq!(
            said[4],
            (
                "commands.version.protocol".into(),
                vec![s("777"), s("0x309")]
            )
        );
        assert_eq!(said[5].1, vec![s("Tue Sep 15 11:20:48 UTC 2026")]);
        assert_eq!(
            said[6],
            ("commands.version.pack.resource".into(), vec![s("97.1")])
        );
        assert_eq!(
            said[7],
            ("commands.version.pack.data".into(), vec![s("121.0")])
        );
        assert_eq!(said[8], ("commands.version.stable.yes".into(), vec![]));
        assert_eq!(said.len(), 9);
    }

    #[test]
    fn only_the_last_query_is_answered() {
        let mut q = DebugQueries::default();
        let block = Waiting::Block {
            state: 1,
            pos: [0, 0, 0],
        };
        assert_eq!(q.start(block.clone()), 0);
        let entity = Waiting::Entity {
            kind: "minecraft:pig",
            pos: [0.0; 3],
        };
        assert_eq!(q.start(entity.clone()), 1);
        // The first one's answer comes too late; the second's makes its command, once.
        assert_eq!(q.answer(0), None);
        assert_eq!(q.answer(1), Some(entity));
        assert_eq!(q.answer(1), None);
    }
}
