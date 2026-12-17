//! With the `bundled-exporters` feature, hands the exporter bundle to the compiler, so the
//! executable carries it and a single downloaded file can prepare the game.
//!
//! The bundle is built before, by `cargo xtask exporters`: compiling it needs a JDK and the
//! official client jar, which no ordinary build should. A build that asks for the bundle and
//! has none fails here, rather than making a release that can't prepare.

use std::path::Path;

const NAME: &str = "ruthenium-exporters.jar";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_BUNDLED_EXPORTERS").is_none() {
        return;
    }
    let var = |name| std::env::var_os(name).expect("cargo sets it");
    let jar = Path::new(&var("CARGO_MANIFEST_DIR"))
        .join("../../target/java")
        .join(NAME);
    println!("cargo:rerun-if-changed={}", jar.display());
    let bytes = match std::fs::read(&jar) {
        Ok(b) => b,
        Err(e) => fail(&format!("{}: {e}", jar.display())),
    };
    if !bytes.starts_with(b"PK\x03\x04") {
        fail(&format!("{} is not a jar", jar.display()));
    }
    let out = Path::new(&var("OUT_DIR")).join(NAME);
    if let Err(e) = std::fs::write(&out, bytes) {
        fail(&format!("{}: {e}", out.display()));
    }
}

fn fail(why: &str) -> ! {
    println!(
        "cargo::error=the bundled-exporters feature needs the exporter bundle ({why}); build it with `cargo xtask exporters`"
    );
    std::process::exit(1)
}
