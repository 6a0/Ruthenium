//! The game's language (`LanguageManager`): the languages the packs in use offer, and
//! the translations of the one chosen over English, as `onResourceManagerReload` makes
//! them. Read on a thread at start-up and whenever the language or the packs change.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use ruthenium_assets::Resources;
use ruthenium_assets::lang::{self, Cap, Deprecated, Languages};

/// The font options the world's assets are built with (Force Unicode Font, Japanese
/// Glyph Variants), as last chosen: a reload reads them as it starts.
static FONT_OPTIONS: AtomicU8 = AtomicU8::new(0);

/// Sets the font options for the reloads from now on.
pub fn set_font_options(options: ruthenium_assets::FontOptions) {
    FONT_OPTIONS.store(
        u8::from(options.uniform) | u8::from(options.jp) << 1,
        Ordering::Relaxed,
    );
}

/// The font options chosen.
pub fn font_options() -> ruthenium_assets::FontOptions {
    let bits = FONT_OPTIONS.load(Ordering::Relaxed);
    ruthenium_assets::FontOptions {
        uniform: bits & 1 != 0,
        jp: bits & 2 != 0,
    }
}

/// The language read from one stack of packs.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The language chosen when it was read (one no pack offers reads as English).
    pub code: String,
    /// What the packs offer, as the Language screen lists them.
    pub languages: Languages,
    pub lang: Arc<HashMap<String, String>>,
    /// Whether its text runs right to left (`isDefaultRightToLeft`).
    pub rtl: bool,
}

/// `onResourceManagerReload` with `code` chosen, of `resources` whose top `server`
/// packs are a server's (what they add is bounded). Where the chosen language can't be
/// read (no pack has its files, or one is broken) the game keeps the one it had; here
/// English alone is read instead, and failing that nothing.
pub fn load(resources: &Resources, code: &str, server: usize) -> Loaded {
    let languages = Languages::of(resources);
    let deprecated = Deprecated::of_game(resources);
    let cap = (server > 0).then(|| Cap {
        first: resources.packs().len().saturating_sub(server),
        max_bytes: crate::resource_reload::MAX_LANG_BYTES,
        max_entries: crate::resource_reload::MAX_LANG_ENTRIES,
    });
    let (stack, rtl) = languages.stack(code);
    let read = |stack: &[&str]| lang::load(resources, stack, deprecated.as_ref(), cap);
    let (lang, rtl) = match read(&stack) {
        Ok(l) => (l, rtl),
        Err(lang::LoadError::Cancelled) => (HashMap::new(), false),
        Err(e) => {
            eprintln!("[ruthenium] the language {code} can't be read ({e}); English instead");
            match read(&[lang::DEFAULT_CODE]) {
                Ok(l) => (l, false),
                Err(e) => {
                    eprintln!("[ruthenium] English can't be read either: {e}");
                    (HashMap::new(), false)
                }
            }
        }
    };
    Loaded {
        code: code.to_owned(),
        languages,
        lang: Arc::new(lang),
        rtl,
    }
}

/// The language of the game's own resources (none of the player's or a server's packs).
pub fn load_vanilla(game: &Path, code: &str) -> Result<Loaded, String> {
    let resources = crate::game_files::vanilla(game)?;
    Ok(load(&resources, code, 0))
}

/// Tests: the imported game (`RUTHENIUM_GAME_DIR`, a relative one from the workspace's
/// root, where cargo is run).
#[cfg(test)]
pub fn test_game_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
    Some(if dir.is_relative() {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(dir)
    } else {
        dir
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// English and the chosen language over it, in the imported game; a code no pack
    /// offers reads as English.
    #[test]
    fn the_chosen_language_goes_over_english() {
        let Some(game) = test_game_dir() else {
            eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
            return;
        };
        let de = load_vanilla(&game, "de_de").unwrap();
        assert_eq!(de.lang.get("gui.done").map(String::as_str), Some("Fertig"));
        assert!(de.languages.get("ja_jp").is_some());
        assert!(!de.rtl);
        let en = load_vanilla(&game, "xx_none").unwrap();
        assert_eq!(en.lang.get("gui.done").map(String::as_str), Some("Done"));
        let he = load_vanilla(&game, "he_il").unwrap();
        assert!(he.rtl);
    }
}
