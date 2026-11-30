//! The options sent again when saved (`super::super::options`).

use super::*;
use ruthenium_data::v26_3::packets::play as pl;

/// The client information packets sent since the last look.
fn informations(r: &mut Rig) -> Vec<Vec<u8>> {
    r.remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) if p[0] == pl::Serverbound::ClientInformation.id() as u8 => Some(p),
            _ => None,
        })
        .collect()
}

fn saved(information: &ClientInformation) -> FrameInput {
    FrameInput {
        information: Some(information.clone()),
        ..FrameInput::default()
    }
}

#[test]
fn saved_options_reach_the_server_when_they_change() {
    let mut r = start(None);
    r.game.phase = Phase::Play;
    r.frame(50);
    informations(&mut r);
    let mut info = ClientInformation::default();
    // The first save in play is sent, even unchanged since the login.
    r.frame_with(0, saved(&info));
    assert_eq!(informations(&mut r), [play::client_information(&info)]);
    // Saved again as it was: nothing.
    r.frame_with(0, saved(&info));
    assert!(informations(&mut r).is_empty());
    // The hat off and the left hand: sent, and the first-person skin follows.
    info.model_parts = 0x3F;
    info.main_hand = ruthenium_protocol::packets::MainHand::Left;
    info.view_distance = 20;
    let f = r.frame_with(0, saved(&info));
    assert_eq!(informations(&mut r), [play::client_information(&info)]);
    let fp = &f.player.first_person;
    assert_eq!((fp.parts, fp.left_handed), (0x3F, true));
}

#[test]
fn options_saved_outside_a_level_are_kept_for_it() {
    let mut r = rig(None);
    let info = ClientInformation {
        allows_listing: false,
        ..ClientInformation::default()
    };
    r.game.manual_ms = Some(1);
    assert!(r.game.frame(saved(&info)));
    assert!(
        informations(&mut r).is_empty(),
        "no level, no player: nothing sent"
    );
    assert_eq!(r.game.information, info);
}
