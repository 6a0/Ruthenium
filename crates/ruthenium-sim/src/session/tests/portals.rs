//! Screens the server or a portal closes: `handleContainerClose`'s
//! `clientSideCloseContainer` (ClientPacketListener.java:1525, LocalPlayer.java:355)
//! closes whatever screen is open, and standing in a nether portal closes a screen not
//! allowed in portals (`handlePortalTransitionEffect`, LocalPlayer.java:961).

use super::*;
use crate::session::PortalScreen;
use ruthenium_data::v26_3::packets::play as pl;

fn events(r: &Rig) -> Vec<SessionEvent> {
    r.events.try_iter().collect()
}

/// The menus' packets sent, and where the ticks ended among them (`None`).
fn sent(r: &mut Rig) -> Vec<Option<Vec<u8>>> {
    let menus = [
        pl::Serverbound::ContainerClick,
        pl::Serverbound::ContainerClose,
    ]
    .map(|p| p.id() as u8);
    r.remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) if menus.contains(&p[0]) => Some(Some(p)),
            Sent::Packet(p) if p[0] == pl::Serverbound::ClientTickEnd.id() as u8 => Some(None),
            _ => None,
        })
        .collect()
}

/// The menus' packets sent, without the ticks' ends.
fn menu_packets(r: &mut Rig) -> Vec<Vec<u8>> {
    sent(r).into_iter().flatten().collect()
}

fn open_chest(r: &mut Rig, container_id: i32) {
    r.packet(play::Clientbound::OpenScreen {
        container_id,
        menu_type: 2,
        title: Tag::String("Chest".into()),
    });
    r.frame(1);
    assert!(r.game.container_screen_open());
    assert_eq!(events(r), [SessionEvent::ContainerOpened]);
}

/// What a portal does to the screen the main thread shows, said in a frame.
fn shows(r: &mut Rig, screen: PortalScreen) {
    r.frame_with(
        0,
        FrameInput {
            portal_screen: Some(screen),
            screen_open: screen != PortalScreen::Stays,
            ..FrameInput::default()
        },
    );
}

/// The server's close closes any screen: the main thread hears first (the chat, the
/// Game Menu, a dialog are its own), then a container screen closes without a word back,
/// and a death screen gives way to a new one, without the cause, its buttons waiting
/// again.
#[test]
fn a_servers_close_closes_whatever_screen_is_open() {
    let mut r = start(None);
    r.frame(50);
    events(&r);
    r.packet(play::Clientbound::ContainerClose { container_id: 0 });
    r.frame(1);
    assert_eq!(events(&r), [SessionEvent::ScreenClosed]);
    assert!(menu_packets(&mut r).is_empty());
    // A chest, closed by any id (the packet's isn't read).
    open_chest(&mut r, 4);
    r.packet(play::Clientbound::ContainerClose { container_id: 9 });
    r.frame(1);
    assert_eq!(
        events(&r),
        [SessionEvent::ScreenClosed, SessionEvent::ContainerClosed]
    );
    assert!(!r.game.container_screen_open());
    assert_eq!(
        r.game.world.as_ref().unwrap().player.menus.container().id,
        0
    );
    assert!(menu_packets(&mut r).is_empty());
    // Dead, on the death screen with its buttons working.
    r.packet(play::Clientbound::SetHealth {
        health: 0.0,
        food: 20,
        saturation: 5.0,
    });
    for _ in 0..25 {
        r.frame(50);
    }
    let died = SessionEvent::Died {
        cause: None,
        hardcore: false,
        score: 0,
    };
    let seen = events(&r);
    assert!(seen.contains(&died) && seen.contains(&SessionEvent::RespawnReady));
    r.packet(play::Clientbound::ContainerClose { container_id: 0 });
    r.frame(1);
    assert_eq!(events(&r), [SessionEvent::ScreenClosed, died]);
    for _ in 0..19 {
        r.frame(50);
    }
    assert!(!events(&r).contains(&SessionEvent::RespawnReady));
    r.frame(50);
    assert_eq!(events(&r), [SessionEvent::RespawnReady]);
    // Alive again under it: the world shows.
    r.packet(play::Clientbound::SetHealth {
        health: 20.0,
        food: 20,
        saturation: 5.0,
    });
    r.packet(play::Clientbound::ContainerClose { container_id: 0 });
    r.frame(1);
    assert_eq!(
        events(&r),
        [SessionEvent::ScreenClosed, SessionEvent::DeathScreenClosed]
    );
}

/// The player stood in a nether portal at `[8, 0, 8]` (its feet and head), with the
/// chunks around loaded, `cooldown` the spawn info's portal cooldown.
fn in_portal(physics: Physics, cooldown: i32) -> Rig {
    let mut r = rig(Some(physics));
    let play::Clientbound::Login(mut l) = login() else {
        unreachable!()
    };
    l.spawn.portal_cooldown = cooldown;
    r.packet(play::Clientbound::Login(l));
    for x in -1..=1 {
        for z in -1..=1 {
            r.packet(chunk(x, z));
        }
    }
    r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
        id: 1,
        position: [8.5, 0.0, 8.5],
        delta: [0.0; 3],
        y_rot: 0.0,
        x_rot: 0.0,
        relatives: 0,
    }));
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_LEVEL_CHUNKS_LOAD_START,
        param: 0.0,
    });
    r.game.manual_ms = Some(0);
    assert!(r.game.frame(FrameInput::default()));
    for _ in 0..3 {
        r.frame(50);
    }
    r.remote.sent();
    events(&r);
    r
}

fn light_portal(r: &mut Rig) {
    let portal = crate::block::state::parse("minecraft:nether_portal[axis=x]").unwrap();
    for y in [0, 1] {
        r.packet(play::Clientbound::BlockUpdate {
            pos: [8, y, 8],
            state: portal,
        });
    }
}

/// A container screen closes in a nether portal as Escape closes it, the server told
/// within the tick (before its end), on the tick after the one the player first stood in
/// it; the chat and the other screens allowed in portals stay.
#[test]
fn a_portal_closes_a_container_screen_telling_the_server() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = in_portal(physics, 0);
    open_chest(&mut r, 4);
    shows(&mut r, PortalScreen::Container);
    light_portal(&mut r);
    // The tick that walks into it.
    r.frame(50);
    assert!(r.game.container_screen_open());
    assert!(
        r.game
            .world
            .as_ref()
            .unwrap()
            .player
            .portal
            .process
            .is_some()
    );
    sent(&mut r);
    r.frame(50);
    assert!(!r.game.container_screen_open());
    assert_eq!(
        sent(&mut r),
        [Some(play::container_close(4)), None],
        "closed within the tick"
    );
    assert_eq!(events(&r), [SessionEvent::ContainerClosed]);
    // A screen allowed there (the chat over the world, a dialog that pauses over a
    // chest) stays.
    shows(&mut r, PortalScreen::Stays);
    open_chest(&mut r, 5);
    for _ in 0..5 {
        r.frame(50);
    }
    assert!(r.game.container_screen_open());
    assert!(menu_packets(&mut r).is_empty());
    assert!(events(&r).is_empty());
}

/// A screen of the main thread's that portals close (a dialog that doesn't pause) is
/// told of, nothing sent; a container screen under it goes, its menu left open.
#[test]
fn a_portal_closes_the_main_threads_screen_and_leaves_a_menu_under_it_open() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = in_portal(physics, 0);
    shows(&mut r, PortalScreen::Closes);
    light_portal(&mut r);
    r.frame(50);
    assert!(events(&r).is_empty());
    r.frame(50);
    assert_eq!(events(&r), [SessionEvent::PortalClosedScreen]);
    assert!(menu_packets(&mut r).is_empty());
    // Over a chest.
    open_chest(&mut r, 6);
    shows(&mut r, PortalScreen::Closes);
    r.frame(50);
    assert!(!r.game.container_screen_open());
    assert_eq!(
        events(&r),
        [
            SessionEvent::PortalClosedScreen,
            SessionEvent::ContainerClosed
        ]
    );
    assert_eq!(
        r.game.world.as_ref().unwrap().player.menus.container().id,
        6
    );
    assert!(menu_packets(&mut r).is_empty());
}

/// On a portal cooldown from the spawn info, a portal stood in only starts the cooldown
/// over: nothing closes until the player has been out of portals for its 10 ticks.
#[test]
fn a_portal_closes_nothing_while_the_cooldown_lasts() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = in_portal(physics, 40);
    open_chest(&mut r, 4);
    shows(&mut r, PortalScreen::Container);
    light_portal(&mut r);
    for _ in 0..60 {
        r.frame(50);
    }
    assert!(r.game.container_screen_open());
    assert!(menu_packets(&mut r).is_empty());
    // (Counted down at the tick's start, set again by its walk through the portal.)
    assert_eq!(r.game.world.as_ref().unwrap().player.portal.cooldown, 10);
}
