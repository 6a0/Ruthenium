//! Readouts of how the client and the server run and what they run with: the client's
//! memory, the server's ticks a second, and the resource packs in use. None of them is
//! about the world, so none hides when a server reduces the debug information (vanilla's
//! debug screen keeps its memory and tick lines then: `DebugEntryMemory.isAllowed`,
//! DebugEntryMemory.java:43-45, `DebugEntryTps.isAllowed`, DebugEntryTps.java:68-70).

use crate::module::SPACE_STYLE;
use ruthenium_sim::tps::TpsReading;
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, PAD_X, PAD_Y, SHADOW, colour, line, lines};
use crate::module::{Category, GLYPH_HEIGHT, HudCtx, HudModule, Painter, SettingDef, by_id};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

fn value(values: &[usize], i: usize) -> usize {
    values.get(i).copied().unwrap_or(0)
}

/// The client's memory, as the system and the renderer count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryUse {
    /// The process's resident set, in bytes (what `ps -o rss` and Task Manager show).
    pub resident: u64,
    /// The machine's RAM, in bytes, where known.
    pub system: Option<u64>,
    /// The GPU memory Ruthenium has allocated itself, in bytes (its own buffers and
    /// images; not the swapchain's), when asked for.
    pub gpu: Option<u64>,
}

/// What the Memory module shows of the client's memory, while it is on: whether to read
/// the GPU's too. The client reads only then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryWanted {
    pub gpu: bool,
}

/// What the editor shows where nothing is known.
const PREVIEW_MEMORY: MemoryUse = MemoryUse {
    resident: 812 << 20,
    system: Some(16 << 30),
    gpu: Some(384 << 20),
};
const PREVIEW_TPS: TpsReading = TpsReading {
    measured: Some(19.9),
    frozen: false,
    stepping: false,
};
const PREVIEW_PACK: &str = "Example Server Pack";

#[derive(Debug)]
pub(crate) struct Memory;

/// Its settings after the line's three, in order.
const MEMORY_UNIT: usize = LINE_SETTINGS;
const MEMORY_SYSTEM: usize = LINE_SETTINGS + 1;
const MEMORY_GPU: usize = LINE_SETTINGS + 2;

/// Whether the Memory module is on, and what it wants read.
pub fn readout_memory_wanted(profile: &Profile) -> Option<MemoryWanted> {
    let i = by_id(Memory.id())?;
    let state = profile.state(i);
    state.enabled.then(|| MemoryWanted {
        gpu: value(&state.values, MEMORY_GPU) != 0,
    })
}

/// `bytes` in the unit asked for: whole MiB as the debug screen counts them
/// (`bytesToMebibytes`, DebugEntryMemory.java:38-40), or GiB with two decimals.
fn amount(bytes: u64, gib: bool) -> String {
    if gib {
        format!("{:.2}", bytes as f64 / f64::from(1u32 << 30))
    } else {
        (bytes >> 20).to_string()
    }
}

/// The Memory module's lines: `Mem: 812 MiB`, or as the debug screen's first memory line
/// with the machine's RAM in the heap's place (`Mem: 4% 812/16384 MiB`,
/// DebugEntryMemory.java:31); the GPU's under it.
fn memory_lines(m: MemoryUse, gib: bool, system: bool, gpu: bool) -> Vec<String> {
    let unit = if gib { "GiB" } else { "MiB" };
    let used = amount(m.resident, gib);
    let mut out = vec![match m.system.filter(|t| system && *t > 0) {
        Some(total) => format!(
            "Mem: {}% {used}/{} {unit}",
            m.resident.saturating_mul(100) / total,
            amount(total, gib)
        ),
        None => format!("Mem: {used} {unit}"),
    }];
    if let Some(g) = m.gpu.filter(|_| gpu) {
        out.push(format!("GPU: {} {unit}", amount(g, gib)));
    }
    out
}

impl HudModule for Memory {
    fn id(&self) -> &'static str {
        "memory"
    }
    fn category(&self) -> Category {
        Category::Performance
    }
    fn symbol(&self) -> Symbol {
        Symbol::Memory
    }
    fn name(&self) -> &'static str {
        "Memory"
    }
    fn about(&self) -> &'static str {
        "How much of your computer's memory Ruthenium holds"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopRight, -4.0, 60.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 3 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice("unit", "Unit", "", &[("mib", "MiB"), ("gib", "GiB")]),
            SettingDef::switch(
                "system",
                "System Total",
                "Your computer's memory beside it, and the share of it in use",
                false,
            ),
            SettingDef::switch(
                "gpu",
                "GPU Memory",
                "The graphics memory Ruthenium has allocated, on a line of its own",
                false,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let m = cx.memory.or(cx.preview.then_some(PREVIEW_MEMORY))?;
        let texts = memory_lines(
            m,
            value(values, MEMORY_UNIT) == 1,
            value(values, MEMORY_SYSTEM) != 0,
            value(values, MEMORY_GPU) != 0,
        );
        Some(lines(p, &texts, values))
    }
}

#[derive(Debug)]
pub(crate) struct Tps;

/// Its settings after the line's three, in order.
const TPS_TARGET: usize = LINE_SETTINGS;
const TPS_HEALTH: usize = LINE_SETTINGS + 1;

/// The game's text colours the rate is shown in by how near the target it is: green
/// from 90% of it, gold from 75%, red under that, aqua when frozen (`ChatFormatting`'s
/// GREEN, GOLD, RED, AQUA; a step while frozen in the frozen colour). The thresholds are
/// the usual servers' (18 and 15 of 20).
const TPS_GOOD: u32 = 0xFF55_FF55;
const TPS_FAIR: u32 = 0xFFFF_AA00;
const TPS_POOR: u32 = 0xFFFF_5555;
const TPS_FROZEN: u32 = 0xFF55_FFFF;

/// A whole rate without decimals (`20`), else with one (`12.5`).
fn rate_text(rate: f32) -> String {
    if rate.fract() == 0.0 {
        format!("{rate:.0}")
    } else {
        format!("{rate:.1}")
    }
}

/// What the TPS module says after its label, and the colour the health colours give
/// it (`None`: the text's own).
fn tps_value(reading: TpsReading, target: f32) -> (String, Option<u32>) {
    if reading.frozen {
        // A `/tick step` runs its ticks: what the debug screen says "frozen - stepping"
        // of (DebugEntryTps.java:31-32).
        let said = if reading.stepping {
            "Stepping"
        } else {
            "Frozen"
        };
        return (said.into(), Some(TPS_FROZEN));
    }
    let Some(measured) = reading.measured else {
        return ("--".into(), None);
    };
    // A hair over the target is the network's jitter, not a faster server: the target.
    // (Far over it is `/tick sprint`, shown as it is.)
    let shown = if measured > target && measured < 1.05 * target {
        target
    } else {
        measured
    };
    let health = match shown / target.max(0.1) {
        r if r >= 0.9 => TPS_GOOD,
        r if r >= 0.75 => TPS_FAIR,
        _ => TPS_POOR,
    };
    (format!("{shown:.1}"), Some(health))
}

impl HudModule for Tps {
    fn id(&self) -> &'static str {
        "tps"
    }
    fn category(&self) -> Category {
        Category::Performance
    }
    fn symbol(&self) -> Symbol {
        Symbol::Tps
    }
    fn name(&self) -> &'static str {
        "TPS"
    }
    fn about(&self) -> &'static str {
        "The server's ticks a second, measured from the time it sends"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopRight, -4.0, 84.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 2 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::switch(
                "target",
                "Target",
                "The rate the server runs at when it keeps up, after the measure",
                true,
            ),
            SettingDef::switch(
                "health",
                "Health Colours",
                "Green near the target, gold under 90% of it, red under 75%",
                true,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let reading = cx.tps.or(cx.preview.then_some(PREVIEW_TPS))?;
        let target = cx.tick_rate;
        let (number, health) = tps_value(reading, target);
        let text = colour(values, 2);
        let tinted = health.filter(|_| value(values, TPS_HEALTH) != 0);
        let mut parts = vec![("TPS: ".to_owned(), text), (number, tinted.unwrap_or(text))];
        if value(values, TPS_TARGET) != 0 && !reading.frozen {
            parts.push((format!(" / {}", rate_text(target)), text));
        }
        let width: f32 = parts.iter().map(|(t, _)| p.width(t)).sum();
        let size = [width + 2.0 * PAD_X, GLYPH_HEIGHT + 2.0 * PAD_Y];
        if value(values, 0) != 0 {
            p.ground(0.0, 0.0, size[0], size[1]);
        }
        let shadow = value(values, 1) != 0;
        let mut x = PAD_X;
        for (t, c) in &parts {
            p.text(format_args!("{t}"), x, PAD_Y, *c, shadow);
            x += p.width(t);
        }
        Some(size)
    }
}

#[derive(Debug)]
pub(crate) struct ResourcePacks;

/// Its settings after the line's three, in order.
const PACKS_SHOW: usize = LINE_SETTINGS;
const PACKS_LAYOUT: usize = LINE_SETTINGS + 1;
const PACKS_DEFAULT: usize = LINE_SETTINGS + 2;
const PACKS_NAMES: usize = LINE_SETTINGS + 3;
const PACKS_LABEL: usize = LINE_SETTINGS + 4;

/// Vanilla's built-in pack and every server pack as the packs screen titles them
/// (`resourcePack.vanilla.name`, ClientPackSource.java:37; `resourcePack.server.name`,
/// DownloadedPackSource.java:49, :235).
const DEFAULT_PACK: &str = "Default";
const SERVER_PACK: &str = "World Specific Resources";
/// Characters of a pack's name shown; the rest is cut.
const PACK_NAME_CHARS: usize = 40;

/// A server pack's line: its description (the line the packs screen shows under the
/// title), or the title where it has none or the player asks for titles.
fn pack_name(description: &str, titles: bool) -> String {
    let d = description.trim();
    if titles || d.is_empty() {
        return SERVER_PACK.to_owned();
    }
    if d.chars().count() > PACK_NAME_CHARS {
        let cut: String = d.chars().take(PACK_NAME_CHARS - 3).collect();
        format!("{}...", cut.trim_end())
    } else {
        d.to_owned()
    }
}

/// A pack of the player's by its title, cut as a server pack's description is.
fn local_name(title: &str) -> String {
    let t = title.trim();
    if t.chars().count() > PACK_NAME_CHARS {
        let cut: String = t.chars().take(PACK_NAME_CHARS - 3).collect();
        format!("{}...", cut.trim_end())
    } else {
        t.to_owned()
    }
}

/// The Resource Packs module's lines for the server's packs `server` (their
/// descriptions, lowest first) over the player's `local` (their titles, lowest
/// first; `None` the game's own, which is at the bottom where there are none): the
/// packs screen's order, the one on top first.
fn pack_lines(server: &[&str], local: &[Option<String>], values: &[usize]) -> Vec<String> {
    let server_only = value(values, PACKS_SHOW) == 1;
    let default = !server_only && value(values, PACKS_DEFAULT) != 0;
    let titles = value(values, PACKS_NAMES) == 1;
    let label = value(values, PACKS_LABEL) != 0;
    // The player's, the top one first (the game's own where it is).
    let below: Vec<String> = if server_only {
        Vec::new()
    } else if local.is_empty() {
        default
            .then(|| DEFAULT_PACK.to_owned())
            .into_iter()
            .collect()
    } else {
        local
            .iter()
            .rev()
            .filter_map(|p| match p {
                Some(t) => Some(local_name(t)),
                None => default.then(|| DEFAULT_PACK.to_owned()),
            })
            .collect()
    };
    let count = server.len() + below.len();
    if value(values, PACKS_LAYOUT) == 1 {
        let what = if server_only {
            "Server Packs"
        } else {
            "Resource Packs"
        };
        return vec![if label {
            format!("{what}: {count}")
        } else {
            count.to_string()
        }];
    }
    let mut out: Vec<String> = Vec::with_capacity(count + 1);
    if label {
        out.push("Resource Packs:".into());
    }
    out.extend(server.iter().rev().map(|d| pack_name(d, titles)));
    out.extend(below);
    if count == 0 {
        match out.first_mut() {
            Some(header) => header.push_str(" None"),
            None => out.push("None".into()),
        }
    }
    out
}

impl HudModule for ResourcePacks {
    fn id(&self) -> &'static str {
        "resource_packs"
    }
    fn category(&self) -> Category {
        Category::Info
    }
    fn symbol(&self) -> Symbol {
        Symbol::Packs
    }
    fn name(&self) -> &'static str {
        "Resource Packs"
    }
    fn about(&self) -> &'static str {
        "The resource packs in use, the server's over the player's and the game's own"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopRight, -4.0, 98.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 5 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "show",
                "Show",
                "Every pack in use, or only those the server sent",
                &[("all", "All Packs"), ("server", "Server Packs")],
            ),
            SettingDef::choice(
                "layout",
                "Layout",
                "",
                &[("list", "List"), ("count", "Count")],
            ),
            SettingDef::switch(
                "default",
                "Default Pack",
                "The game's own pack, under the others as the packs screen lists it",
                true,
            ),
            SettingDef::choice(
                "names",
                "Server Packs Named",
                "By what each pack says of itself, or as the packs screen titles them",
                &[("description", "Description"), ("title", "Title")],
            ),
            SettingDef::switch("label", "Label", "\"Resource Packs:\" before them", true),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let server: Vec<&str> = match cx.packs {
            Some(packs) => packs.iter().map(String::as_str).collect(),
            None if cx.preview => vec![PREVIEW_PACK],
            None => return None,
        };
        let texts = pack_lines(&server, cx.local_packs, values);
        Some(if let [one] = texts.as_slice() {
            line(p, one, values)
        } else {
            lines(p, &texts, values)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, MODULES};
    use ruthenium_ui::hud::HudExtras;

    /// Each text a module drew with its colour, and its size.
    type Drawn = (Vec<(String, u32)>, [f32; 2]);

    /// What the module `id` draws with its default settings but for `set`.
    fn drawn(id: &str, cx: &HudCtx<'_>, set: &[(usize, usize)]) -> Option<Drawn> {
        let m = MODULES[by_id(id).unwrap()];
        let mut values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
        for &(i, v) in set {
            values[i] = v;
        }
        let mut out = HudExtras::new();
        let size = m.draw(
            cx,
            &values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        let texts: Vec<(String, u32)> = out
            .texts()
            .iter()
            .map(|t| (t.text.clone(), t.color))
            .collect();
        match size {
            Some(size) => Some((texts, size)),
            None => {
                assert!(texts.is_empty() && out.quads().is_empty(), "{id}");
                None
            }
        }
    }

    /// The texts of what `id` draws, one string each.
    fn said(id: &str, cx: &HudCtx<'_>, set: &[(usize, usize)]) -> Option<Vec<String>> {
        drawn(id, cx, set).map(|(t, _)| t.into_iter().map(|(s, _)| s).collect())
    }

    const MIB: u64 = 1 << 20;

    #[test]
    fn memory_is_told_as_the_debug_screen_tells_it() {
        let names = KeyNames::default();
        let use_ = MemoryUse {
            resident: 345 * MIB + 1234,
            system: Some(16_000 * MIB),
            gpu: Some(1536 * MIB),
        };
        let cx = HudCtx {
            memory: Some(use_),
            ..HudCtx::empty(&names)
        };
        // Whole MiB by default, on the line's ground: "Mem: 345 MiB".
        let (texts, size) = drawn("memory", &cx, &[]).unwrap();
        assert_eq!(texts, [("Mem: 345 MiB".to_owned(), 0xFFFF_FFFF)]);
        assert_eq!(size, [6.0 * 12.0 + 6.0, 12.0]);
        // With the machine's: its share, floored, as the debug screen's.
        assert_eq!(
            said("memory", &cx, &[(MEMORY_SYSTEM, 1)]).unwrap(),
            ["Mem: 2% 345/16000 MiB"]
        );
        // In GiB, and the GPU's on a line of its own.
        assert_eq!(
            said("memory", &cx, &[(MEMORY_UNIT, 1), (MEMORY_GPU, 1)]).unwrap(),
            ["Mem: 0.34 GiB", "GPU: 1.50 GiB"]
        );
        let (_, two) = drawn("memory", &cx, &[(MEMORY_GPU, 1)]).unwrap();
        assert_eq!(two[1], 8.0 + 9.0 + 4.0);
        // No GPU count known, or no total: the line without them.
        let bare = HudCtx {
            memory: Some(MemoryUse {
                system: None,
                gpu: None,
                ..use_
            }),
            ..cx
        };
        assert_eq!(
            said("memory", &bare, &[(MEMORY_SYSTEM, 1), (MEMORY_GPU, 1)]).unwrap(),
            ["Mem: 345 MiB"]
        );
        // Not read: nothing, but the stand-in in the editor.
        let unknown = HudCtx::empty(&names);
        assert_eq!(said("memory", &unknown, &[]), None);
        let preview = HudCtx {
            preview: true,
            ..unknown
        };
        assert_eq!(said("memory", &preview, &[]).unwrap(), ["Mem: 812 MiB"]);
        // The client reads the memory only while the module is on, the GPU's only when
        // it is shown.
        let mut p = Profile::default();
        assert_eq!(readout_memory_wanted(&p), None);
        let i = by_id("memory").unwrap();
        p.state_mut(i).enabled = true;
        assert_eq!(readout_memory_wanted(&p), Some(MemoryWanted { gpu: false }));
        p.state_mut(i).values[MEMORY_GPU] = 1;
        assert_eq!(readout_memory_wanted(&p), Some(MemoryWanted { gpu: true }));
    }

    #[test]
    fn the_servers_rate_is_coloured_by_how_near_its_target_it_is() {
        let names = KeyNames::default();
        let at = |measured: f32, tick_rate: f32| HudCtx {
            tps: Some(TpsReading {
                measured: Some(measured),
                frozen: false,
                stepping: false,
            }),
            tick_rate,
            ..HudCtx::empty(&names)
        };
        // The label, the rate in its health's colour, the target.
        let white = 0xFFFF_FFFF;
        let (texts, size) = drawn("tps", &at(19.94, 20.0), &[]).unwrap();
        assert_eq!(
            texts,
            [
                ("TPS: ".to_owned(), white),
                ("19.9".to_owned(), TPS_GOOD),
                (" / 20".to_owned(), white)
            ]
        );
        assert_eq!(size, [6.0 * 14.0 + 6.0, 12.0]);
        let colour_of = |cx: &HudCtx<'_>| drawn("tps", cx, &[]).unwrap().0[1].1;
        assert_eq!(colour_of(&at(18.0, 20.0)), TPS_GOOD);
        assert_eq!(colour_of(&at(17.9, 20.0)), TPS_FAIR);
        assert_eq!(colour_of(&at(15.0, 20.0)), TPS_FAIR);
        assert_eq!(colour_of(&at(14.9, 20.0)), TPS_POOR);
        // At `/tick rate 10`, 10 is good; the target with its decimal where it has one.
        assert_eq!(colour_of(&at(10.0, 10.0)), TPS_GOOD);
        assert_eq!(
            said("tps", &at(12.5, 12.5), &[]).unwrap(),
            ["TPS: ", "12.5", " / 12.5"]
        );
        // Jitter a hair over the target reads as the target; a sprint as it is.
        assert_eq!(said("tps", &at(20.3, 20.0), &[]).unwrap()[1], "20.0");
        assert_eq!(said("tps", &at(21.5, 20.0), &[]).unwrap()[1], "21.5");
        assert_eq!(said("tps", &at(80.0, 20.0), &[]).unwrap()[1], "80.0");
        // Without the colours and the target.
        assert_eq!(
            drawn("tps", &at(9.0, 20.0), &[(TPS_HEALTH, 0), (TPS_TARGET, 0)])
                .unwrap()
                .0,
            [("TPS: ".to_owned(), white), ("9.0".to_owned(), white)]
        );
        // Frozen: said so; still measuring: dashes.
        let frozen = HudCtx {
            tps: Some(TpsReading {
                measured: None,
                frozen: true,
                stepping: false,
            }),
            ..at(0.0, 20.0)
        };
        assert_eq!(
            drawn("tps", &frozen, &[]).unwrap().0,
            [
                ("TPS: ".to_owned(), white),
                ("Frozen".to_owned(), TPS_FROZEN)
            ]
        );
        // Frozen with a step's ticks to run (`/tick step`): stepping, in the same colour,
        // without the target.
        let stepping = HudCtx {
            tps: Some(TpsReading {
                measured: None,
                frozen: true,
                stepping: true,
            }),
            ..at(0.0, 20.0)
        };
        assert_eq!(
            drawn("tps", &stepping, &[]).unwrap().0,
            [
                ("TPS: ".to_owned(), white),
                ("Stepping".to_owned(), TPS_FROZEN)
            ]
        );
        // A sprint far over the target: its rate as measured, in the good colour.
        assert_eq!(
            drawn("tps", &at(2_400.0, 20.0), &[]).unwrap().0,
            [
                ("TPS: ".to_owned(), white),
                ("2400.0".to_owned(), TPS_GOOD),
                (" / 20".to_owned(), white)
            ]
        );
        let measuring = HudCtx {
            tps: Some(TpsReading::default()),
            ..at(0.0, 20.0)
        };
        assert_eq!(
            said("tps", &measuring, &[]).unwrap(),
            ["TPS: ", "--", " / 20"]
        );
        // Not in a world: nothing, but in the editor.
        assert_eq!(said("tps", &HudCtx::empty(&names), &[]), None);
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        assert_eq!(said("tps", &preview, &[]).unwrap()[1], "19.9");
    }

    #[test]
    fn the_packs_are_listed_as_the_packs_screen_orders_them() {
        let names = KeyNames::default();
        let packs = vec![
            "Siege Textures".to_owned(),
            String::new(),
            "A pack whose description runs on far longer than a line should".to_owned(),
        ];
        let cx = HudCtx {
            packs: Some(&packs),
            ..HudCtx::empty(&names)
        };
        // The top one first, the game's own last; one without a description by its title.
        assert_eq!(
            said("resource_packs", &cx, &[]).unwrap(),
            [
                "Resource Packs:",
                "A pack whose description runs on far...",
                "World Specific Resources",
                "Siege Textures",
                "Default"
            ]
        );
        // Only the server's, by their titles, without the label.
        assert_eq!(
            said(
                "resource_packs",
                &cx,
                &[(PACKS_SHOW, 1), (PACKS_NAMES, 1), (PACKS_LABEL, 0)]
            )
            .unwrap(),
            [SERVER_PACK; 3]
        );
        // Counted.
        assert_eq!(
            said("resource_packs", &cx, &[(PACKS_LAYOUT, 1)]).unwrap(),
            ["Resource Packs: 4"]
        );
        assert_eq!(
            said("resource_packs", &cx, &[(PACKS_LAYOUT, 1), (PACKS_SHOW, 1)]).unwrap(),
            ["Server Packs: 3"]
        );
        assert_eq!(
            said(
                "resource_packs",
                &cx,
                &[(PACKS_LAYOUT, 1), (PACKS_DEFAULT, 0), (PACKS_LABEL, 0)]
            )
            .unwrap(),
            ["3"]
        );
        // The player's packs under the server's, the game's own where they put it.
        let local = [
            Some("Siege Font".to_owned()),
            None,
            Some("Crisp Stone".to_owned()),
        ];
        let with_local = HudCtx {
            local_packs: &local,
            ..cx
        };
        assert_eq!(
            said("resource_packs", &with_local, &[(PACKS_LABEL, 0)]).unwrap()[3..],
            ["Crisp Stone", "Default", "Siege Font"]
        );
        assert_eq!(
            said(
                "resource_packs",
                &with_local,
                &[(PACKS_LAYOUT, 1), (PACKS_DEFAULT, 0)]
            )
            .unwrap(),
            ["Resource Packs: 5"]
        );
        assert_eq!(
            said(
                "resource_packs",
                &with_local,
                &[(PACKS_SHOW, 1), (PACKS_LAYOUT, 1)]
            )
            .unwrap(),
            ["Server Packs: 3"]
        );
        // No server packs: the game's own alone, or none.
        let none: Vec<String> = Vec::new();
        let plain = HudCtx {
            packs: Some(&none),
            ..cx
        };
        assert_eq!(
            said("resource_packs", &plain, &[]).unwrap(),
            ["Resource Packs:", "Default"]
        );
        let (_, one_line) = drawn("resource_packs", &plain, &[(PACKS_SHOW, 1)]).unwrap();
        assert_eq!(
            said("resource_packs", &plain, &[(PACKS_SHOW, 1)]).unwrap(),
            ["Resource Packs: None"]
        );
        assert_eq!(one_line[1], 12.0);
        assert_eq!(
            said(
                "resource_packs",
                &plain,
                &[(PACKS_SHOW, 1), (PACKS_LABEL, 0)]
            )
            .unwrap(),
            ["None"]
        );
        // Off a server: nothing; in the editor, a stand-in.
        assert_eq!(said("resource_packs", &HudCtx::empty(&names), &[]), None);
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        assert_eq!(
            said("resource_packs", &preview, &[]).unwrap(),
            ["Resource Packs:", PREVIEW_PACK, "Default"]
        );
    }

    #[test]
    fn their_settings_come_back_from_the_file() {
        let mut p = Profile::default();
        for (id, set) in [
            ("memory", vec![(MEMORY_UNIT, 1), (MEMORY_GPU, 1)]),
            ("tps", vec![(TPS_TARGET, 0)]),
            ("resource_packs", vec![(PACKS_SHOW, 1), (PACKS_NAMES, 1)]),
        ] {
            let s = p.state_mut(by_id(id).unwrap());
            s.enabled = true;
            for (i, v) in set {
                s.values[i] = v;
            }
        }
        let text = p.to_toml();
        for line in [
            "unit = \"gib\"\nsystem = false\ngpu = true",
            "target = false\nhealth = true",
            "show = \"server\"\nlayout = \"list\"\ndefault = true\nnames = \"title\"",
            "[hud.tps]\nenabled = true",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        assert_eq!(Profile::parse(&text), Ok(p));
    }
}
