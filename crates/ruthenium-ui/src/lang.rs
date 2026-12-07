//! The menus' words in the game's language. Where a label of Ruthenium's menus is
//! vanilla's text, it is looked up by vanilla's translation key in the language the
//! player chose (`LanguageManager`'s, as the game reads it), with vanilla's English as
//! the fallback while no language is read (no imported game, or before it is loaded).
//! Ruthenium's own words stay English.
//!
//! The language is the menus' thread's: the menus set it when it is read or changes, and
//! screens look labels up as they lay out (never as they draw), laying out again when
//! [`generation`] moves.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

thread_local! {
    static LANG: RefCell<Option<Arc<HashMap<String, String>>>> = const { RefCell::new(None) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// The language the menus on this thread speak (`None`: vanilla's English).
pub fn set(lang: Option<Arc<HashMap<String, String>>>) {
    LANG.with(|l| *l.borrow_mut() = lang);
    GENERATION.with(|g| g.set(g.get() + 1));
}

/// The language the menus on this thread speak, if one is read.
pub fn current() -> Option<Arc<HashMap<String, String>>> {
    LANG.with(|l| l.borrow().clone())
}

/// Moves whenever the language is set: what was looked up before may say otherwise now.
pub fn generation() -> u64 {
    GENERATION.with(Cell::get)
}

/// Vanilla's text of `key` in the menus' language, if it has it.
pub fn lookup(key: &str) -> Option<String> {
    LANG.with(|l| l.borrow().as_ref().and_then(|m| m.get(key).cloned()))
}

/// Vanilla's text of `key` in the menus' language, else `english` (vanilla's English
/// for it).
pub fn tr(key: &str, english: &'static str) -> Cow<'static, str> {
    LANG.with(|l| {
        l.borrow()
            .as_ref()
            .and_then(|m| m.get(key))
            .map_or(Cow::Borrowed(english), |t| Cow::Owned(t.clone()))
    })
}

/// The same with arguments for its `%s` (and `%1$s`) places, as a translatable text
/// fills them (`TranslatableContents`; `%%` is a percent sign).
pub fn tr_with(key: &str, english: &'static str, args: &[&str]) -> String {
    fill(&tr(key, english), args)
}

/// `format` with `%s` taking the next of `args`, `%<n>$s` the n-th, `%%` a percent
/// sign; a place with no argument says nothing, and anything else stays as it is.
fn fill(format: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(format.len());
    let mut next = 0;
    let mut rest = format;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(r) = after.strip_prefix('%') {
            out.push('%');
            rest = r;
            continue;
        }
        if let Some(r) = after.strip_prefix('s') {
            out.push_str(args.get(next).copied().unwrap_or(""));
            next += 1;
            rest = r;
            continue;
        }
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Some(r) = after[digits..].strip_prefix("$s")
        {
            let n: usize = after[..digits].parse().unwrap_or(0);
            out.push_str(
                n.checked_sub(1)
                    .and_then(|i| args.get(i))
                    .copied()
                    .unwrap_or(""),
            );
            rest = r;
            continue;
        }
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The menus' labels that are vanilla's words, by their English (as the code has them,
/// vanilla's own `en_us`) and vanilla's translation key.
const LABELS: &[(&str, &str)] = &[
    ("Multiplayer", "menu.multiplayer"),
    ("Options...", "menu.options"),
    ("Quit Game", "menu.quit"),
    ("Done", "gui.done"),
    ("Cancel", "gui.cancel"),
    ("Back", "gui.back"),
    ("Yes", "gui.yes"),
    ("No", "gui.no"),
    ("Acknowledge", "gui.acknowledge"),
    ("Join Server", "selectServer.select"),
    ("Direct Connection", "selectServer.direct"),
    ("Add Server", "selectServer.add"),
    ("Edit", "selectServer.edit"),
    ("Delete", "selectServer.delete"),
    ("Refresh", "selectServer.refresh"),
    ("Server Name", "manageServer.enterName"),
    ("Server Address", "manageServer.enterIp"),
    ("Back to Game", "menu.returnToGame"),
    ("Disconnect", "menu.disconnect"),
    ("Back to Server List", "gui.toMenu"),
    ("Respawn", "deathScreen.respawn"),
    ("Title Screen", "deathScreen.titleScreen"),
    ("Spectate World", "deathScreen.spectate"),
    ("Open Pack Folder", "pack.openFolder"),
    ("Leave Bed", "multiplayer.stopSleeping"),
    ("Font Settings...", "options.font"),
];

/// The labels [`label`] translates, by their English and key.
pub fn labels() -> impl Iterator<Item = (&'static str, &'static str)> {
    LABELS.iter().map(|&(e, k)| (k, e))
}

/// A label of the menus in their language where it is vanilla's words (`LABELS`), else
/// as it is.
pub fn label(english: &str) -> Cow<'_, str> {
    match LABELS.iter().find(|(e, _)| *e == english) {
        Some((_, key)) => lookup(key).map_or(Cow::Borrowed(english), Cow::Owned),
        None => Cow::Borrowed(english),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_language_and_fall_back_to_english() {
        set(None);
        assert_eq!(tr("gui.done", "Done"), "Done");
        assert_eq!(tr_with("options.chunks", "%s Chunks", &["12"]), "12 Chunks");
        let before = generation();
        let de: HashMap<String, String> = [
            ("gui.done", "Fertig"),
            ("options.chunks", "%s Chunks"),
            ("options.generic_value", "%2$s ist %1$s"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        set(Some(Arc::new(de)));
        assert!(generation() > before);
        assert_eq!(tr("gui.done", "Done"), "Fertig");
        assert_eq!(label("Done"), "Fertig");
        // Ruthenium's own words stay as they are.
        assert_eq!(label("Ruthenium Options"), "Ruthenium Options");
        // A key the language lacks shows the English.
        assert_eq!(tr("gui.back", "Back"), "Back");
        assert_eq!(
            tr_with("options.generic_value", "%s: %s", &["A", "B"]),
            "B ist A"
        );
        set(None);
        assert_eq!(tr("gui.done", "Done"), "Done");
    }
}
