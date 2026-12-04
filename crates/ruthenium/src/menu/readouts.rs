//! What the menus gather for the readout modules (`ruthenium_mods`'s Memory and Resource
//! Packs; TPS is measured by the session): the client's memory, read at most twice a
//! second and only while the Memory module is on, and the server packs' names.

use std::time::{Duration, Instant};

use ruthenium_mods::{MemoryUse, MemoryWanted};
use ruthenium_protocol::text::{Lang, StyledText};

/// How often the memory is read: as often as the debug screen's allocation rate is
/// (`UPDATE_INTERVAL_MS`, DebugEntryMemory.java:48). Reading is a system call or two
/// (and the GPU's counts), never one a frame.
const MEMORY_EVERY: Duration = Duration::from_millis(500);
/// Characters of a pack's description kept for its name.
const PACK_NAME_CHARS: usize = 64;

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct Readouts {
    /// When the memory was last read, whether the GPU's was asked for, and what was read
    /// (`None`: the system does not say).
    memory: Option<(Instant, bool, Option<MemoryUse>)>,
}

impl Readouts {
    /// The memory to show this frame: none while the Memory module is off (`wanted`),
    /// else what `read` gave at most [`MEMORY_EVERY`] ago, for the GPU or not as asked.
    pub(super) fn memory(
        &mut self,
        now: Instant,
        wanted: Option<MemoryWanted>,
        read: impl FnOnce(bool) -> Option<MemoryUse>,
    ) -> Option<MemoryUse> {
        let Some(wanted) = wanted else {
            self.memory = None;
            return None;
        };
        if let Some((at, gpu, m)) = self.memory
            && gpu == wanted.gpu
            && now.saturating_duration_since(at) < MEMORY_EVERY
        {
            return m;
        }
        let m = read(wanted.gpu);
        self.memory = Some((now, wanted.gpu, m));
        m
    }
}

/// A server pack's name in the Resource Packs readout: the first line of its description
/// (a text component, translated with the stack's `lang`) as plain text, without
/// formatting codes, control characters or format characters (a pack's text could
/// otherwise read in another order than it is, see [`super::packs::is_format_char`]),
/// at most [`PACK_NAME_CHARS`] characters; empty where it says nothing.
pub(super) fn pack_name(description: &serde_json::Value, lang: &dyn Lang) -> String {
    let text = StyledText::from_json_in(description, lang).plain();
    let first = text
        .split(['\n', '\r'])
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let mut out = String::new();
    let mut chars = first.chars();
    let mut kept = 0;
    while let Some(c) = chars.next() {
        if c == '\u{a7}' {
            // A formatting code and its letter.
            chars.next();
            continue;
        }
        if c.is_control() || super::packs::is_format_char(c) {
            continue;
        }
        if kept == PACK_NAME_CHARS {
            break;
        }
        out.push(c);
        kept += 1;
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn memory_is_read_twice_a_second_while_it_is_shown() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut r = Readouts::default();
        let mut reads = 0;
        let mut read = |gpu: bool| {
            reads += 1;
            Some(MemoryUse {
                resident: reads << 20,
                system: None,
                gpu: gpu.then_some(7),
            })
        };
        let on = Some(MemoryWanted { gpu: false });
        // Off: nothing read.
        assert_eq!(r.memory(at(0), None, &mut read), None);
        // On: read, then kept for half a second, then read again.
        assert_eq!(r.memory(at(0), on, &mut read).unwrap().resident, 1 << 20);
        assert_eq!(r.memory(at(499), on, &mut read).unwrap().resident, 1 << 20);
        assert_eq!(r.memory(at(500), on, &mut read).unwrap().resident, 2 << 20);
        // The GPU's asked for: read at once with it.
        let gpu = Some(MemoryWanted { gpu: true });
        assert_eq!(r.memory(at(600), gpu, &mut read).unwrap().gpu, Some(7));
        assert_eq!(r.memory(at(700), gpu, &mut read).unwrap().resident, 3 << 20);
        // Off again and on: read anew.
        assert_eq!(r.memory(at(800), None, &mut read), None);
        assert_eq!(r.memory(at(900), gpu, &mut read).unwrap().resident, 4 << 20);
        drop(read);
        assert_eq!(reads, 4);
        // A system that does not say: nothing shown, and not asked every frame.
        let mut asked = 0;
        let mut r = Readouts::default();
        for ms in [0, 100, 200] {
            let m = r.memory(at(ms), on, |_| {
                asked += 1;
                None
            });
            assert_eq!(m, None);
        }
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_pack_is_named_by_the_first_line_of_its_description() {
        let lang: HashMap<String, String> =
            [("pack.siege".to_owned(), "Siege Textures".to_owned())].into();
        let name = |v: serde_json::Value| pack_name(&v, &lang);
        assert_eq!(
            name(serde_json::json!("\u{a7}6Gold \u{a7}lPack\nline two")),
            "Gold Pack"
        );
        assert_eq!(
            name(serde_json::json!({"translate": "pack.siege", "color": "gold"})),
            "Siege Textures"
        );
        assert_eq!(
            name(serde_json::json!(["", {"text": "\n\nAfter blanks"}])),
            "After blanks"
        );
        // Format characters and controls go; long ones are cut.
        assert_eq!(name(serde_json::json!("No\u{202e}seY\u{7}")), "NoseY");
        assert_eq!(
            name(serde_json::json!("x".repeat(100))).len(),
            PACK_NAME_CHARS
        );
        assert_eq!(name(serde_json::json!("")), "");
        assert_eq!(name(serde_json::Value::Null), "");
    }
}
