//! `ruthenium licences`: the licences of Ruthenium and of everything in it.

use std::io::Write as _;
use std::process::ExitCode;

/// What `cargo xtask licences` wrote, compressed. Release builds carry it.
#[cfg(feature = "bundled-licences")]
const BUILT_IN: Option<&[u8]> = Some(include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/licences/ruthenium-licences.txt.zz"
)));
#[cfg(not(feature = "bundled-licences"))]
const BUILT_IN: Option<&[u8]> = None;

pub fn run() -> ExitCode {
    let Some(packed) = BUILT_IN else {
        println!(
            "Ruthenium is free software under the GNU General Public License, version 3 or\n\
             later, and comes with no warranty: https://github.com/6a0/Ruthenium\n\
             This development build doesn't carry the licences of the libraries in it:\n\
             `cargo xtask licences` writes them to target/licences."
        );
        return ExitCode::SUCCESS;
    };
    let mut out = std::io::stdout().lock();
    let written = std::io::copy(&mut flate2::read::ZlibDecoder::new(packed), &mut out)
        .and_then(|_| out.flush());
    match written {
        // `| head` has read enough.
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            eprintln!("ruthenium: {e}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}
