//! The TPS module's measure (`crate::tps`) as the session keeps it: fed by the time
//! packets as they arrive, started again by every ticking state (a new rate, freezing, a
//! sprint's ends) and a new server, and published with every frame.

use super::*;
use crate::tps::TpsReading;

/// A time packet with `game_time`, then a frame `ms` later; the frame's reading.
fn time(r: &mut Rig, game_time: i64, ms: i64) -> TpsReading {
    r.packet(play::Clientbound::SetTime {
        game_time,
        clocks: Vec::new(),
    });
    r.frame(ms).hud.tps
}

fn ticking(r: &mut Rig, tick_rate: f32, frozen: bool) -> TpsReading {
    r.packet(play::Clientbound::TickingState { tick_rate, frozen });
    r.frame(0).hud.tps
}

#[test]
fn the_servers_rate_is_measured_from_its_time_packets() {
    let mut r = start(None);
    assert_eq!(r.frame(0).hud.tps, TpsReading::default());
    // A packet a second with 20 ticks more each: 20 a second from the second one on.
    assert_eq!(time(&mut r, 1_000, 1_000).measured, None);
    for i in 1..4 {
        assert_eq!(time(&mut r, 1_000 + 20 * i, 1_000).measured, Some(20.0));
    }
    // Half the rate announced (`/tick rate 10`): measured anew, a packet every 2 s.
    assert_eq!(ticking(&mut r, 10.0, false).measured, None);
    assert_eq!(time(&mut r, 1_080, 2_000).measured, None);
    assert_eq!(time(&mut r, 1_100, 2_000).measured, Some(10.0));
    // The same state again (as at either end of a `/tick sprint`) starts it anew too.
    assert_eq!(ticking(&mut r, 10.0, false).measured, None);
    assert_eq!(time(&mut r, 1_120, 2_000).measured, None);
    assert_eq!(time(&mut r, 1_140, 2_000).measured, Some(10.0));
    // Frozen: said so, packets or not; thawed, measured anew.
    let frozen = ticking(&mut r, 10.0, true);
    assert_eq!((frozen.frozen, frozen.measured), (true, None));
    assert!(time(&mut r, 1_100, 2_000).frozen);
    assert_eq!(ticking(&mut r, 10.0, false), TpsReading::default());
    assert_eq!(time(&mut r, 1_100, 0).measured, None);
    assert_eq!(time(&mut r, 1_120, 2_000).measured, Some(10.0));
    // Another server behind a proxy: from nothing again, even where its game time is
    // later than the last one's.
    r.packet(play::Clientbound::StartConfiguration);
    r.game.phase = Phase::Play;
    r.packet(login());
    assert_eq!(time(&mut r, 50_000, 1_000).measured, None);
    assert_eq!(time(&mut r, 50_020, 1_000).measured, Some(20.0));
}
