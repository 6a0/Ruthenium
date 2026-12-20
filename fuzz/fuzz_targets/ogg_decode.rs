//! The input is a sound file of a pack.
#![no_main]

use std::panic::catch_unwind;

use libfuzzer_sys::fuzz_target;
use ruthenium_assets::Limits;
use ruthenium_audio::decode::{Decoder, decode_limited};
use ruthenium_fuzz::{fix_ogg_checksums, game_sounds, init, tolerate_panics};

/// Packets of a stream decoded for one input: a stream is read as it plays, however long
/// it is, so what counts is that each packet ends.
const STREAM_PACKETS: usize = 2048;

fn seeds() -> Vec<Vec<u8>> {
    game_sounds(6)
}

fuzz_target!(init: {
    init(seeds);
    tolerate_panics();
}, |data: &[u8]| {
    // The pages' checksums made right, so that what was changed reaches the decoder.
    let mut sound = data.to_vec();
    fix_ogg_checksums(&mut sound);
    // As the loader does it: a sound decoded whole, or a stream's packets one by one,
    // each where a panic in the decoder costs that sound alone.
    let bytes = sound.clone();
    let _ = catch_unwind(move || decode_limited(bytes, &Limits::untrusted(), usize::MAX).is_ok());
    let bytes = sound;
    let _ = catch_unwind(move || {
        let Ok(mut stream) = Decoder::with_limits(bytes, &Limits::untrusted()) else {
            return;
        };
        let mut samples = Vec::new();
        for _ in 0..STREAM_PACKETS {
            samples.clear();
            if !matches!(stream.next_into(&mut samples), Ok(true)) {
                break;
            }
        }
    });
});
