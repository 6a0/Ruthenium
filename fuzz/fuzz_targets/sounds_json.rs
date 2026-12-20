//! The input is a pack's `sounds.json`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ruthenium_assets::Limits;
use ruthenium_audio::events::{SoundEvents, SoundsJson};
use ruthenium_fuzz::init;
use ruthenium_javamath::random::JavaRandom;

/// A file with a little of everything: plain names, sounds with every number, events
/// that name each other in a ring, a replacement.
fn seeds() -> Vec<Vec<u8>> {
    let all = br#"{"a": {"sounds": ["f/a", {"name": "f/b", "weight": 3, "volume": 0.5, "pitch": 1.5, "stream": true, "attenuation_distance": 8, "preload": true}, {"name": "b", "type": "event", "weight": 2}], "subtitle": "s.a"},
        "b": {"replace": true, "sounds": [{"name": "c", "type": "event"}, "f/c"]},
        "c": {"sounds": [{"name": "a", "type": "event", "volume": 2}]}}"#;
    vec![
        all.to_vec(),
        br#"{"a": {"sounds": ["f/a"]}}"#.to_vec(),
        br#"{"a": {"sounds": [{"name": "a", "type": "event"}]}}"#.to_vec(),
    ]
}

fuzz_target!(init: init(seeds), |data: &[u8]| {
    let (events, _) = SoundEvents::load(
        [SoundsJson {
            namespace: "minecraft",
            pack: "server",
            bytes: data,
            limits: Limits::untrusted(),
        }],
        |_| true,
    );
    let names: Vec<String> = events.names().take(64).map(str::to_owned).collect();
    let mut random = JavaRandom::new(7);
    for name in &names {
        let _ = events.get(name);
        for _ in 0..4 {
            let _ = events.choose(name, &mut random);
        }
    }
});
