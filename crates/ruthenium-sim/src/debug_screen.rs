//! The debug screen (F3): its entries and which of them show
//! (`DebugScreenEntries`, `DebugScreenEntryList`, `DebugScreenProfile`), how their lines are
//! shared out between the screen's two sides (`DebugScreenOverlay`), the samples of its
//! charts (`LocalSampleLogger`), and what the game thread reads of the level for it.
//!
//! The entries are vanilla's but for those that can show nothing here: the ones only an
//! integrated server has the numbers for, those of the Java heap and the sound files
//! kept decoded, and the development views of the level that this client does not draw.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// An entry's status (`DebugScreenEntryStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugEntryStatus {
    Never,
    /// Shown while the debug screen is up.
    InOverlay,
    AlwaysOn,
}

impl DebugEntryStatus {
    pub const ALL: [DebugEntryStatus; 3] = [
        DebugEntryStatus::Never,
        DebugEntryStatus::InOverlay,
        DebugEntryStatus::AlwaysOn,
    ];

    /// `getSerializedName`.
    pub fn name(self) -> &'static str {
        match self {
            DebugEntryStatus::Never => "never",
            DebugEntryStatus::InOverlay => "inOverlay",
            DebugEntryStatus::AlwaysOn => "alwaysOn",
        }
    }

    fn from_name(name: &str) -> Option<DebugEntryStatus> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// An entry of the debug screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugEntry {
    /// Its identifier's path (`minecraft:fps` is `fps`).
    pub id: &'static str,
    /// Drawn in the world (`DebugEntryCategory.RENDERER`), not a text.
    pub renderer: bool,
    /// Shown though the server reduces the debug info (`isAllowed(true)`).
    pub reduced: bool,
}

const fn text(id: &'static str, reduced: bool) -> DebugEntry {
    DebugEntry {
        id,
        renderer: false,
        reduced,
    }
}

const fn renderer(id: &'static str) -> DebugEntry {
    DebugEntry {
        id,
        renderer: true,
        reduced: false,
    }
}

pub const CROSSHAIR: &str = "3d_crosshair";
pub const CHUNK_BORDERS: &str = "chunk_borders";
pub const HITBOXES: &str = "entity_hitboxes";
pub const FPS: &str = "fps";

/// The entries, in the order of their identifiers, in which they show.
pub const ENTRIES: &[DebugEntry] = &[
    renderer(CROSSHAIR),
    text("biome", false),
    renderer(CHUNK_BORDERS),
    text("chunk_render_stats", true),
    text("chunk_source_stats", true),
    text("day_count", false),
    renderer(HITBOXES),
    text("entity_render_stats", true),
    text(FPS, true),
    text("game_version", true),
    text("gpu_utilization", true),
    text("heightmap", false),
    text("light_levels", false),
    text("looking_at_block_state", false),
    text("looking_at_block_tags", false),
    text("looking_at_entity", false),
    text("looking_at_entity_tags", false),
    text("looking_at_fluid_state", false),
    text("looking_at_fluid_tags", false),
    text("memory", true),
    text("particle_render_stats", false),
    text("player_position", false),
    text("player_section_position", true),
    text("player_speed", false),
    text("post_effects", false),
    text("simple_performance_impactors", true),
    text("sound_mood", false),
    text("system_specs", true),
    text("tps", true),
];

/// The entry of an identifier.
pub fn entry(id: &str) -> Option<&'static DebugEntry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// `DebugScreenProfile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugProfile {
    Default,
    Performance,
}

impl DebugProfile {
    pub const ALL: [DebugProfile; 2] = [DebugProfile::Default, DebugProfile::Performance];

    pub fn name(self) -> &'static str {
        match self {
            DebugProfile::Default => "default",
            DebugProfile::Performance => "performance",
        }
    }

    fn statuses(self) -> &'static [(&'static str, DebugEntryStatus)] {
        use DebugEntryStatus::{AlwaysOn, InOverlay};
        match self {
            DebugProfile::Default => &[
                (CROSSHAIR, InOverlay),
                ("game_version", InOverlay),
                ("tps", InOverlay),
                (FPS, InOverlay),
                ("memory", InOverlay),
                ("system_specs", InOverlay),
                ("player_position", InOverlay),
                ("player_section_position", InOverlay),
                ("simple_performance_impactors", InOverlay),
            ],
            DebugProfile::Performance => &[
                ("tps", InOverlay),
                (FPS, AlwaysOn),
                ("gpu_utilization", InOverlay),
                ("memory", InOverlay),
                ("simple_performance_impactors", InOverlay),
            ],
        }
    }
}

/// Each entry's status and whether the debug screen is up (`DebugScreenEntryList`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugEntries {
    /// The profile the statuses are, until one is changed.
    profile: Option<DebugProfile>,
    statuses: BTreeMap<&'static str, DebugEntryStatus>,
    overlay: bool,
}

impl Default for DebugEntries {
    fn default() -> DebugEntries {
        DebugEntries::of(DebugProfile::Default)
    }
}

impl DebugEntries {
    fn of(profile: DebugProfile) -> DebugEntries {
        DebugEntries {
            profile: Some(profile),
            statuses: profile.statuses().iter().copied().collect(),
            overlay: false,
        }
    }

    /// The statuses as the settings keep them: a profile's name, or each entry's status
    /// (`fps=alwaysOn,tps=inOverlay`).
    pub fn saved(&self) -> String {
        if let Some(p) = self.profile {
            return p.name().to_owned();
        }
        let each: Vec<String> = self
            .statuses
            .iter()
            .map(|(id, s)| format!("{id}={}", s.name()))
            .collect();
        each.join(",")
    }

    /// [`Self::saved`]'s statuses; what is not an entry or a status is left out.
    pub fn load(saved: &str) -> DebugEntries {
        if let Some(p) = DebugProfile::ALL.into_iter().find(|p| p.name() == saved) {
            return DebugEntries::of(p);
        }
        DebugEntries {
            profile: None,
            statuses: saved
                .split(',')
                .filter_map(|e| {
                    let (id, status) = e.split_once('=')?;
                    let status = DebugEntryStatus::from_name(status.trim())?;
                    Some((entry(id.trim())?.id, status))
                })
                .collect(),
            overlay: false,
        }
    }

    /// The profile in use, if no status was changed since it was chosen.
    pub fn profile(&self) -> Option<DebugProfile> {
        self.profile
    }

    /// `loadProfile`.
    pub fn set_profile(&mut self, profile: DebugProfile) {
        *self = DebugEntries {
            overlay: self.overlay,
            ..DebugEntries::of(profile)
        };
    }

    /// `getStatus`.
    pub fn status(&self, id: &str) -> DebugEntryStatus {
        self.statuses
            .get(id)
            .copied()
            .unwrap_or(DebugEntryStatus::Never)
    }

    /// `setStatus`.
    pub fn set_status(&mut self, id: &str, status: DebugEntryStatus) {
        if let Some(e) = entry(id) {
            self.profile = None;
            self.statuses.insert(e.id, status);
        }
    }

    /// `toggleStatus`: whether the entry shows now.
    pub fn toggle_status(&mut self, id: &str) -> bool {
        use DebugEntryStatus::{AlwaysOn, InOverlay, Never};
        let (status, shown) = match self.statuses.get(id) {
            Some(AlwaysOn) => (Never, false),
            Some(InOverlay) if self.overlay => (Never, false),
            Some(InOverlay) => (AlwaysOn, true),
            Some(Never) if self.overlay => (InOverlay, true),
            Some(Never) | None => (AlwaysOn, true),
        };
        self.set_status(id, status);
        shown
    }

    /// Whether the debug screen is up (`isOverlayVisible`).
    pub fn overlay(&self) -> bool {
        self.overlay
    }

    pub fn set_overlay(&mut self, on: bool) {
        self.overlay = on;
    }

    /// `isCurrentlyEnabled`: on, or on with the debug screen while it is up, and not
    /// hidden by the server's reduced debug info.
    pub fn enabled(&self, id: &str, reduced_debug_info: bool) -> bool {
        let on = match self.status(id) {
            DebugEntryStatus::AlwaysOn => true,
            DebugEntryStatus::InOverlay => self.overlay,
            DebugEntryStatus::Never => false,
        };
        on && (!reduced_debug_info || entry(id).is_some_and(|e| e.reduced))
    }

    /// `getCurrentlyEnabled`, in the entries' order.
    pub fn current(&self, reduced_debug_info: bool) -> impl Iterator<Item = &'static str> + '_ {
        ENTRIES
            .iter()
            .map(|e| e.id)
            .filter(move |id| self.enabled(id, reduced_debug_info))
    }
}

/// The lines of the debug screen's two sides; an empty one leaves a gap. The texts hold
/// vanilla's formatting codes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugLines {
    pub left: Vec<String>,
    pub right: Vec<String>,
}

/// What the entries' texts are handed to (`DebugScreenDisplayer`).
#[derive(Debug, Clone, Default)]
pub struct DebugDisplay {
    lines: DebugLines,
    regular: Vec<String>,
    groups: Vec<(&'static str, Vec<String>)>,
}

impl DebugDisplay {
    /// `addPriorityLine`: at the top of the shorter side.
    pub fn priority(&mut self, line: String) {
        let DebugLines { left, right } = &mut self.lines;
        if left.len() > right.len() {
            right.push(line);
        } else {
            left.push(line);
        }
    }

    /// `addLine`.
    pub fn line(&mut self, line: String) {
        self.regular.push(line);
    }

    /// `addToGroup`: under the group's earlier lines.
    pub fn group(&mut self, group: &'static str, lines: impl IntoIterator<Item = String>) {
        let i = self
            .groups
            .iter()
            .position(|(g, _)| *g == group)
            .unwrap_or_else(|| {
                self.groups.push((group, Vec::new()));
                self.groups.len() - 1
            });
        self.groups[i].1.extend(lines);
    }

    /// The two sides (`DebugScreenOverlay.extractRenderState`): the first lines, half of
    /// the others and half of the groups on each, a gap after each part; and under the
    /// left one `footer`, the keys while the debug screen is up.
    pub fn finish(self, footer: Option<[String; 3]>) -> DebugLines {
        let DebugLines {
            mut left,
            mut right,
        } = self.lines;
        for side in [&mut left, &mut right] {
            if !side.is_empty() {
                side.push(String::new());
            }
        }
        let mut regular = self.regular;
        if !regular.is_empty() {
            let rest = regular.split_off(regular.len().div_ceil(2));
            left.append(&mut regular);
            left.push(String::new());
            if !rest.is_empty() {
                right.extend(rest);
                right.push(String::new());
            }
        }
        let middle = self.groups.len().div_ceil(2);
        for (i, (_, lines)) in self.groups.into_iter().enumerate() {
            if !lines.is_empty() {
                let side = if i < middle { &mut left } else { &mut right };
                side.extend(lines);
                side.push(String::new());
            }
        }
        if let Some(footer) = footer {
            left.push(String::new());
            left.extend(footer);
        }
        DebugLines { left, right }
    }
}

/// Samples a chart keeps (`LocalSampleLogger.CAPACITY`).
pub const SAMPLES: usize = 240;

/// A chart's last samples, oldest first (`LocalSampleLogger`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Samples<T>(VecDeque<T>);

impl<T> Default for Samples<T> {
    fn default() -> Samples<T> {
        Samples(VecDeque::new())
    }
}

impl<T: Copy> Samples<T> {
    pub fn push(&mut self, sample: T) {
        if self.0.len() == SAMPLES {
            self.0.pop_front();
        }
        self.0.push_back(sample);
    }

    pub fn to_vec(&self) -> Vec<T> {
        self.0.iter().copied().collect()
    }
}

/// A server tick's times in nanoseconds (`TpsDebugDimensions`): the whole tick, the tick
/// method, the tasks and the idle rest.
pub type TickSample = [i64; 4];

/// A block or a fluid the camera looks at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookedAt {
    pub pos: [i32; 3],
    pub id: &'static str,
    pub properties: Vec<(&'static str, String)>,
    /// Its tags without the `#`, in order.
    pub tags: Vec<String>,
}

/// What the game thread reads for the entries, every tick while they are wanted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugReadings {
    pub brand: Option<String>,
    /// Packets a second, sent and received, averaged as vanilla does.
    pub sent: f32,
    pub received: f32,
    pub block: Option<LookedAt>,
    pub fluid: Option<LookedAt>,
    /// The entity under the crosshair: its type and that type's tags.
    pub entity: Option<(&'static str, Vec<String>)>,
    /// The sky and block light at the camera entity's feet.
    pub light: (u8, u8),
    /// The heights there: the surface, what blocks motion, and that without leaves;
    /// none where no chunk is.
    pub heights: Option<[i32; 3]>,
    /// The camera entity's last tick's way, in blocks.
    pub speed: f64,
    pub entities: usize,
    /// The sections that have some.
    pub entity_sections: usize,
    pub simulation_distance: i32,
    pub chunks: usize,
}

/// What the main thread asks of the game thread for the debug screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebugWants {
    /// [`DebugReadings`], every tick.
    pub readings: bool,
    /// The fps charts are up: the server's tick times are asked for
    /// (`ClientDebugSubscriber.requestedSubscriptions`).
    pub ticks: bool,
    /// The network charts are up: a ping request every tick (`PingDebugMonitor`).
    pub ping: bool,
}

/// The charts' samples that come from the connection.
#[derive(Debug, Clone, Default)]
pub struct DebugSamples {
    pub ticks: Samples<TickSample>,
    /// Milliseconds a round trip.
    pub ping: Samples<i64>,
    /// Bytes received a tick.
    pub bandwidth: Samples<i64>,
}

/// What the main thread and the game thread share for the debug screen.
#[derive(Debug, Default)]
pub struct DebugShared {
    wants: AtomicU8,
    readings: Mutex<Arc<DebugReadings>>,
    samples: Mutex<DebugSamples>,
}

impl DebugShared {
    pub fn set_wants(&self, w: DebugWants) {
        let bits = u8::from(w.readings) | u8::from(w.ticks) << 1 | u8::from(w.ping) << 2;
        self.wants.store(bits, Ordering::Relaxed);
    }

    pub fn wants(&self) -> DebugWants {
        let bits = self.wants.load(Ordering::Relaxed);
        DebugWants {
            readings: bits & 1 != 0,
            ticks: bits & 2 != 0,
            ping: bits & 4 != 0,
        }
    }

    pub fn readings(&self) -> Arc<DebugReadings> {
        self.readings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn publish(&self, r: DebugReadings) {
        *self.readings.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(r);
    }

    pub fn samples(&self) -> MutexGuard<'_, DebugSamples> {
        self.samples.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_entries_are_in_their_identifiers_order_and_the_profiles_name_them() {
        assert!(ENTRIES.is_sorted_by(|a, b| a.id < b.id));
        for p in DebugProfile::ALL {
            assert!(p.statuses().iter().all(|(id, _)| entry(id).is_some()));
        }
    }

    #[test]
    fn a_toggle_goes_by_whether_the_debug_screen_is_up() {
        use DebugEntryStatus::{AlwaysOn, InOverlay, Never};
        let mut e = DebugEntries::default();
        // Never set, it is on for good; then off, and on again.
        assert!(e.toggle_status(CHUNK_BORDERS));
        assert_eq!(e.status(CHUNK_BORDERS), AlwaysOn);
        assert!(!e.toggle_status(CHUNK_BORDERS));
        assert_eq!(e.status(CHUNK_BORDERS), Never);
        // Off, toggled with the debug screen up: only while it is.
        e.set_overlay(true);
        assert!(e.toggle_status(CHUNK_BORDERS));
        assert_eq!(e.status(CHUNK_BORDERS), InOverlay);
        assert!(e.enabled(CHUNK_BORDERS, false));
        e.set_overlay(false);
        assert!(!e.enabled(CHUNK_BORDERS, false));
        // With it down: on for good; with it up again: off.
        assert!(e.toggle_status(CHUNK_BORDERS));
        assert_eq!(e.status(CHUNK_BORDERS), AlwaysOn);
        assert!(
            !e.enabled(CHUNK_BORDERS, true),
            "reduced debug info hides it"
        );
        e.set_status(CHUNK_BORDERS, InOverlay);
        e.set_overlay(true);
        assert!(!e.toggle_status(CHUNK_BORDERS));
        assert_eq!(e.status(CHUNK_BORDERS), Never);
    }

    #[test]
    fn the_default_profile_shows_only_with_the_debug_screen() {
        let mut e = DebugEntries::default();
        assert_eq!(e.current(false).count(), 0);
        e.set_overlay(true);
        let all: Vec<_> = e.current(false).collect();
        assert_eq!(
            all,
            [
                "3d_crosshair",
                "fps",
                "game_version",
                "memory",
                "player_position",
                "player_section_position",
                "simple_performance_impactors",
                "system_specs",
                "tps"
            ]
        );
        assert!(
            !e.current(true)
                .any(|id| id == "player_position" || id == CROSSHAIR)
        );
        e.set_overlay(false);
        e.set_profile(DebugProfile::Performance);
        assert_eq!(e.current(true).collect::<Vec<_>>(), [FPS]);
    }

    #[test]
    fn the_statuses_are_saved_and_read_back() {
        let mut e = DebugEntries::load("performance");
        assert_eq!(e.profile(), Some(DebugProfile::Performance));
        assert_eq!(e.saved(), "performance");
        e.set_status("biome", DebugEntryStatus::InOverlay);
        assert_eq!(e.profile(), None);
        let again = DebugEntries::load(&e.saved());
        assert_eq!(again, e);
        // What this version does not know is left out.
        let odd = DebugEntries::load("fps=alwaysOn,what=never,tps=perhaps,,biome");
        assert_eq!(odd.saved(), "fps=alwaysOn");
    }

    #[test]
    fn the_lines_are_shared_out_as_vanilla_does() {
        let mut d = DebugDisplay::default();
        d.priority("p1".into());
        d.priority("p2".into());
        d.priority("p3".into());
        for l in ["a", "b", "c"] {
            d.line(l.into());
        }
        d.group("one", lines(&["1a"]));
        d.group("two", lines(&["2a"]));
        d.group("none", Vec::new());
        d.group("one", lines(&["1b"]));
        let out = d.finish(Some(["x".into(), "y".into(), "z".into()]));
        assert_eq!(
            out.left,
            lines(&[
                "p1", "p3", "", "a", "b", "", "1a", "1b", "", "2a", "", "", "x", "y", "z"
            ])
        );
        assert_eq!(out.right, lines(&["p2", "", "c", ""]));
        // One line alone leaves the right side empty.
        let mut d = DebugDisplay::default();
        d.line("a".into());
        let out = d.finish(None);
        assert_eq!((out.left, out.right), (lines(&["a", ""]), Vec::new()));
    }

    #[test]
    fn a_chart_keeps_its_last_240_samples() {
        let mut s = Samples::default();
        (0..250i64).for_each(|i| s.push(i));
        let v = s.to_vec();
        assert_eq!((v.len(), v[0], v[239]), (240, 10, 249));
    }

    #[test]
    fn what_is_wanted_crosses_to_the_game_thread() {
        let s = DebugShared::default();
        assert_eq!(s.wants(), DebugWants::default());
        let w = DebugWants {
            readings: true,
            ticks: false,
            ping: true,
        };
        s.set_wants(w);
        assert_eq!(s.wants(), w);
    }
}
