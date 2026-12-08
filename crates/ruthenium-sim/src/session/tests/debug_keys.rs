//! The debug keys' work on the game thread (`KeyboardHandler.handleDebugKeys`): F3 + N
//! asks the server for a game mode, F3 + C and F3 + I copy commands and the chat says
//! so, F3 + I asks the server for a block's or an entity's data and copies what the
//! answer makes.

use super::*;
use crate::session::debug_keys::DebugAction;
use ruthenium_data::v26_3::packets::play as pl;

fn keys(r: &mut Rig, actions: Vec<DebugAction>) {
    r.frame_with(
        1,
        FrameInput {
            debug_actions: actions,
            ..FrameInput::default()
        },
    );
}

/// The packets sent since the last call, but the tick's and the movement's.
fn sent(r: &mut Rig) -> Vec<Vec<u8>> {
    r.remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) => Some(p),
            _ => None,
        })
        .filter(|p| {
            ![
                pl::Serverbound::ClientTickEnd,
                pl::Serverbound::MovePlayerPos,
                pl::Serverbound::MovePlayerPosRot,
                pl::Serverbound::MovePlayerRot,
                pl::Serverbound::MovePlayerStatusOnly,
                pl::Serverbound::PlayerLoaded,
                pl::Serverbound::ClientInformation,
            ]
            .iter()
            .any(|k| p[0] == k.id() as u8)
        })
        .collect()
}

/// What was copied since the last call.
fn copied(r: &Rig) -> Vec<String> {
    r.events
        .try_iter()
        .filter_map(|e| match e {
            SessionEvent::DebugClipboard(text) => Some(text),
            _ => None,
        })
        .collect()
}

/// The translation keys of the chat's lines, newest first.
fn lines(r: &mut Rig) -> Vec<String> {
    let f = r.frame(1);
    f.hud
        .texts
        .chat
        .iter()
        .filter_map(|m| {
            let Tag::Compound(c) = &*m.content else {
                return None;
            };
            let Some(Tag::List(extra)) = c.get("extra") else {
                return None;
            };
            extra
                .get(2)?
                .as_compound()?
                .string("translate")
                .map(str::to_owned)
        })
        .collect()
}

#[test]
fn spectate_asks_for_spectator_and_back_with_permission() {
    let mut r = start(None);
    r.frame(1);
    sent(&mut r);
    // Without the gamemaster's permission: the chat says so, nothing is asked.
    keys(&mut r, vec![DebugAction::Spectate]);
    assert!(sent(&mut r).is_empty());
    assert_eq!(lines(&mut r), ["debug.creative_spectator.error"]);
    // An operator, put in survival: spectator is asked for.
    r.game.world.as_mut().unwrap().player.permission_level = 2;
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_CHANGE_GAME_MODE,
        param: 0.0,
    });
    r.frame(1);
    keys(&mut r, vec![DebugAction::Spectate]);
    assert_eq!(sent(&mut r), [play::change_game_mode(play::SPECTATOR)]);
    // The server makes it so: back to survival, the game mode before.
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_CHANGE_GAME_MODE,
        param: 3.0,
    });
    r.frame(1);
    keys(&mut r, vec![DebugAction::Spectate]);
    assert_eq!(sent(&mut r), [play::change_game_mode(play::SURVIVAL)]);
    // The same game mode again keeps the one before.
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_CHANGE_GAME_MODE,
        param: 3.0,
    });
    r.frame(1);
    keys(&mut r, vec![DebugAction::Spectate]);
    assert_eq!(sent(&mut r), [play::change_game_mode(play::SURVIVAL)]);
    // A respawn's previous game mode is the one to go back to; with none, creative.
    for (previous, back) in [
        (Some(play::ADVENTURE), play::ADVENTURE),
        (None, play::CREATIVE),
    ] {
        let mut info = spawn(0, "minecraft:overworld");
        info.game_type = play::SPECTATOR;
        info.previous_game_type = previous;
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(info),
            data_to_keep: 0,
        });
        r.frame(1);
        r.game.world.as_mut().unwrap().player.permission_level = 2;
        keys(&mut r, vec![DebugAction::Spectate]);
        assert_eq!(sent(&mut r), [play::change_game_mode(back)]);
    }
}

#[test]
fn copy_location_copies_a_teleport_unless_debug_info_is_reduced() {
    let mut r = start(None);
    r.frame(1);
    copied(&r);
    {
        let p = &mut r.game.world.as_mut().unwrap().player;
        p.y_rot = -45.5;
        p.x_rot = 10.0;
    }
    keys(&mut r, vec![DebugAction::CopyLocation]);
    assert_eq!(
        copied(&r),
        ["/execute in minecraft:overworld run tp @s 8.50 0.00 8.50 -45.50 10.00"]
    );
    assert_eq!(lines(&mut r), ["debug.copy_location.message"]);
    // Reduced debug info: nothing (the key is no debug action then).
    r.game.reduced_debug_info = true;
    keys(&mut r, vec![DebugAction::CopyLocation]);
    assert!(copied(&r).is_empty());
    assert_eq!(lines(&mut r), ["debug.copy_location.message"]);
}

#[test]
fn clear_chat_empties_it_and_say_adds_a_line() {
    let mut r = start(None);
    keys(
        &mut r,
        vec![
            DebugAction::Say(debug_translated("debug.reload_chunks.message")),
            DebugAction::Say(debug_translated("debug.version.header")),
        ],
    );
    assert_eq!(
        lines(&mut r),
        ["debug.version.header", "debug.reload_chunks.message"]
    );
    keys(&mut r, vec![DebugAction::ClearChat]);
    assert!(lines(&mut r).is_empty());
}

#[test]
fn an_answer_makes_the_command_of_the_query_waiting() {
    let mut r = start(None);
    r.frame(1);
    copied(&r);
    let id = r
        .game
        .debug_queries
        .start(super::super::debug_keys::tests_waiting_entity());
    // Another transaction's answer is dropped.
    r.packet(play::Clientbound::TagQuery {
        transaction_id: id + 1,
        tag: None,
    });
    r.frame(1);
    assert!(copied(&r).is_empty());
    let mut tag = Compound::new();
    tag.put("UUID", Tag::IntArray(vec![1, 2, 3, 4]));
    tag.put("Health", Tag::Float(8.0));
    r.packet(play::Clientbound::TagQuery {
        transaction_id: id,
        tag: Some(Tag::Compound(tag)),
    });
    r.frame(1);
    assert_eq!(
        copied(&r),
        ["/summon minecraft:pig 1.00 2.00 3.00 {Health: 8.0f}"]
    );
    assert_eq!(lines(&mut r), ["debug.inspect.server.entity"]);
}

/// F3 + I on the block under the player, with the prepared game's blocks: the server is
/// asked with permission, the client's data is used with Shift, none without permission.
#[test]
fn copy_recreate_asks_the_server_for_the_block_under_the_crosshair() {
    let Some(physics) = physics() else { return };
    let mut r = start(Some(physics));
    r.frame(100);
    {
        let p = &mut r.game.world.as_mut().unwrap().player;
        p.x_rot = 90.0;
        p.old_rot = (p.y_rot, 90.0);
    }
    r.frame(1);
    sent(&mut r);
    copied(&r);
    let stone = "/setblock 8 -1 8 minecraft:stone";
    // No permission: the block alone, as the client has it.
    keys(
        &mut r,
        vec![DebugAction::CopyRecreateCommand { shift: false }],
    );
    assert!(sent(&mut r).is_empty());
    assert_eq!(copied(&r), [stone]);
    assert_eq!(lines(&mut r), ["debug.inspect.client.block"]);
    // An operator: the server is asked, and its answer copied.
    r.game.world.as_mut().unwrap().player.permission_level = 2;
    keys(
        &mut r,
        vec![DebugAction::CopyRecreateCommand { shift: false }],
    );
    assert_eq!(sent(&mut r), [play::block_entity_tag_query(0, [8, -1, 8])]);
    assert!(copied(&r).is_empty());
    r.packet(play::Clientbound::TagQuery {
        transaction_id: 0,
        tag: None,
    });
    r.frame(1);
    assert_eq!(copied(&r), [stone]);
    // With Shift: the client's data, no question.
    keys(
        &mut r,
        vec![DebugAction::CopyRecreateCommand { shift: true }],
    );
    assert!(sent(&mut r).is_empty());
    assert_eq!(copied(&r), [stone]);
    // Reduced debug info: nothing.
    r.game.reduced_debug_info = true;
    keys(
        &mut r,
        vec![DebugAction::CopyRecreateCommand { shift: false }],
    );
    assert!(sent(&mut r).is_empty() && copied(&r).is_empty());
}
