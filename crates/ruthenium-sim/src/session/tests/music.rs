//! The music the situation asks for (`Minecraft.getSituationalMusic` and
//! `getMusicVolume`) and the jukebox songs (`LevelEventHandler`) as the session finds
//! them.

use ruthenium_audio::music::Music;
use serde_json::json;

use super::*;

const BACKGROUND: &str = "minecraft:audio/background_music";
const VOLUME: &str = "minecraft:audio/music_volume";

fn environment(r: &mut Rig) -> &mut Environment {
    let w = r.game.world.as_mut().expect("a level");
    Arc::make_mut(&mut w.environment)
}

fn boss(flags: u8) -> play::Clientbound {
    play::Clientbound::BossEvent {
        id: 7,
        event: play::BossEvent::Add {
            name: Tag::String("dragon".into()),
            progress: 1.0,
            color: 0,
            overlay: 0,
            flags,
        },
    }
}

/// The menus' music outside a level; in one, the level's where the camera is: creative's
/// for a creative player, under water's under water, the dragon's in the End under a
/// bar that asks for it; the music volume there; none starts while the level loads.
#[test]
fn the_situation_asks_for_vanillas_music() {
    let r = rig(None);
    let menu = r.game.music_situation();
    assert_eq!(menu.music, Some(Music::MENU));
    assert_eq!((menu.volume, menu.loading), (1.0, false));
    let mut r = start(None);
    // The test dimension type has no music.
    assert_eq!(r.game.music_situation().music, None);
    let overworld = json!({
        "creative": {"max_delay": 24000, "min_delay": 12000, "sound": "minecraft:music.creative"},
        "default": {"max_delay": 24000, "min_delay": 12000, "sound": "minecraft:music.game"},
        "underwater": {"max_delay": 24000, "min_delay": 12000, "sound": "minecraft:music.under_water"},
    });
    environment(&mut r)
        .attributes
        .insert(BACKGROUND.into(), overworld);
    environment(&mut r)
        .attributes
        .insert(VOLUME.into(), json!(0.25));
    // (The test's login is in creative.)
    let abilities = &mut r.game.world.as_mut().unwrap().player.abilities;
    (abilities.instabuild, abilities.may_fly) = (false, false);
    let s = r.game.music_situation();
    assert_eq!(s.music, Some(Music::GAME));
    assert_eq!(s.volume, 0.25);
    // Creative is instabuild with flight.
    let w = r.game.world.as_mut().unwrap();
    w.player.abilities.instabuild = true;
    assert_eq!(r.game.music_situation().music, Some(Music::GAME));
    r.game.world.as_mut().unwrap().player.abilities.may_fly = true;
    assert_eq!(r.game.music_situation().music, Some(Music::CREATIVE));
    // The level loading screen.
    let w = r.game.world.as_mut().unwrap();
    w.load = Some(LevelLoad::start(0));
    assert!(r.game.music_situation().loading);
    r.game.world.as_mut().unwrap().load = None;
    assert!(!r.game.music_situation().loading);
    // A boss bar that asks for music, in the End only.
    r.packet(boss(2));
    r.frame(0);
    assert_eq!(r.game.music_situation().music, Some(Music::CREATIVE));
    r.game.world.as_mut().unwrap().dimension = "minecraft:the_end".into();
    assert_eq!(r.game.music_situation().music, Some(Music::END_BOSS));
    // One that darkens the sky and makes fog doesn't.
    r.packet(play::Clientbound::BossEvent {
        id: 7,
        event: play::BossEvent::Remove,
    });
    r.packet(boss(1 | 4));
    r.frame(0);
    assert_eq!(r.game.music_situation().music, Some(Music::CREATIVE));
}

/// A jukebox song's sound event and name: as the server sent them, as the game's own
/// entry of that name has them, else as vanilla's songs are named.
#[test]
fn jukebox_songs_are_read_as_sent_or_as_the_games_own() {
    let mut song = ruthenium_protocol::nbt::Compound::new();
    let mut sound = ruthenium_protocol::nbt::Compound::new();
    sound.put("sound_id", Tag::String("custom:song".into()));
    song.put("sound_event", Tag::Compound(sound));
    song.put("description", Tag::String("A song".into()));
    song.put("length_in_seconds", Tag::Float(10.0));
    song.put("comparator_output", Tag::Int(3));
    let mut r = rig(physics());
    r.game.configured.registries.push((
        "minecraft:jukebox_song".into(),
        vec![
            entry("minecraft:cat", None),
            entry("custom:song", Some(Tag::Compound(song))),
            entry("minecraft:pigstep", None),
        ],
    ));
    if let Some(p) = &mut r.game.physics {
        let mut local = HashMap::new();
        local.insert(
            "minecraft:pigstep".to_owned(),
            json!({"sound_event": "music_disc.pigstep_master", "description": {"translate": "x"}}),
        );
        Arc::make_mut(&mut p.registries).insert("minecraft:jukebox_song".into(), local);
    }
    let (sound, name) = r.game.record_song(1).unwrap();
    assert_eq!(
        (&*sound, name),
        ("custom:song", Tag::String("A song".into()))
    );
    let (sound, name) = r.game.record_song(0).unwrap();
    assert_eq!(&*sound, "minecraft:music_disc.cat");
    assert_eq!(
        name.as_compound().unwrap().string("translate"),
        Some("jukebox_song.minecraft.cat")
    );
    if r.game.physics.is_some() {
        let (sound, _) = r.game.record_song(2).unwrap();
        assert_eq!(&*sound, "minecraft:music_disc.pigstep_master");
    }
    assert_eq!(r.game.record_song(3), None);
    assert_eq!(r.game.record_song(-1), None);
}
