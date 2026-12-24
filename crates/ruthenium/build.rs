//! Links the Windows program so that the libraries it is linked to come from Windows's own
//! folder only (`LOAD_LIBRARY_SEARCH_SYSTEM32`), not from beside it: it is first started
//! from the Downloads folder, where a web page may have left one of the same name.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
