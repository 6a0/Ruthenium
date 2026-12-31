//! Vanilla's toasts (`ToastManager`, ToastManager.java:23-272): up to five slots of 32
//! units down the right edge, each toast sliding in, staying, and sliding out again,
//! the rest waiting their turn: `AdvancementToast` (an advancement done),
//! `RecipeToast` (recipes unlocked) and `SystemToast` (a notice: chat that can't be
//! verified, a server pack's download, packs that failed). A system toast keeps
//! vanilla's places and times but is drawn by the client as a glass slab
//! ([`ToastManager::system_toasts`], `modern::toast`), so it shows on the menus too,
//! before the game's own pictures are loaded. The music's "now playing" toast is drawn
//! elsewhere.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_protocol::advancement::AdvancementType;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::Lang;
use ruthenium_sim::advancements::Display;
use ruthenium_sim::item::Stack;

use super::dialog::DialogLayers;
use super::text::{HudMemory, Wrap};
use super::{HudItem, HudItemOwner, HudSprites, WHITE};

/// `ToastManager.SLOT_COUNT`.
pub const TOAST_SLOTS: usize = 5;
/// `Toast.DEFAULT_WIDTH`, `Toast.SLOT_HEIGHT`.
pub const TOAST_WIDTH: i32 = 160;
pub const TOAST_HEIGHT: i32 = 32;
/// `ToastInstance.SLIDE_ANIMATION_DURATION_MS`.
pub const TOAST_SLIDE_MS: i64 = 600;
/// `AdvancementToast.DISPLAY_TIME`, `RecipeToast.DISPLAY_TIME`.
pub const TOAST_DISPLAY_MS: f64 = 5000.0;

/// A sound a toast plays (`SimpleSoundInstance.forUI(sound, 1, 1)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToastSound {
    /// `ui.toast.in` (`Toast.Visibility.SHOW`).
    In,
    /// `ui.toast.out` (`Toast.Visibility.HIDE`).
    Out,
    /// `ui.toast.challenge_complete` (a challenge's `AdvancementToast`).
    ChallengeComplete,
}

impl ToastSound {
    /// The sound event's id.
    pub fn event(self) -> &'static str {
        match self {
            ToastSound::In => "minecraft:ui.toast.in",
            ToastSound::Out => "minecraft:ui.toast.out",
            ToastSound::ChallengeComplete => "minecraft:ui.toast.challenge_complete",
        }
    }
}

/// `Toast.Visibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Show,
    Hide,
}

impl Visibility {
    fn sound(self) -> ToastSound {
        match self {
            Visibility::Show => ToastSound::In,
            Visibility::Hide => ToastSound::Out,
        }
    }
}

/// `SystemToast.SystemToastId`: which notice a system toast is (one of each at a time,
/// for `addOrUpdate`), and how long it stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemToastId {
    /// `PACK_LOAD_FAILURE`: a reload of the resources failed.
    PackLoadFailure,
    /// `PACK_COPY_FAILURE`: packs dropped on the window weren't copied.
    PackCopyFailure,
    /// The server packs' download (`DownloadedPackSource.createDownloadNotifier`'s own
    /// id).
    PackDownload,
    /// `UNSECURE_SERVER_WARNING`: the server's chat can't be verified.
    UnsecureServerWarning,
    /// Ruthenium's own: the downloaded program installed itself.
    Installed,
    /// Ruthenium's own: no graphics card is in use, the processor draws the game.
    SoftwareGpu,
    /// Ruthenium's own: the settings' file is damaged.
    SettingsFile,
    /// Ruthenium's own: the HUD profile's file is damaged.
    HudFile,
}

impl SystemToastId {
    /// Whether it is about the server, and goes when its session does.
    fn of_session(self) -> bool {
        matches!(
            self,
            SystemToastId::PackDownload | SystemToastId::UnsecureServerWarning
        )
    }

    /// `SystemToastId.displayTime`.
    pub fn display_ms(self) -> f64 {
        match self {
            SystemToastId::UnsecureServerWarning => 10_000.0,
            SystemToastId::SoftwareGpu | SystemToastId::SettingsFile | SystemToastId::HudFile => {
                20_000.0
            }
            _ => 5000.0,
        }
    }
}

/// What a system toast says: its title and the line under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemText {
    pub title: String,
    pub message: Option<String>,
}

/// A system toast where it shows ([`ToastManager::system_toasts`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShownSystemToast<'a> {
    pub text: &'a SystemText,
    /// Its first slot (of [`TOAST_SLOTS`], each [`TOAST_HEIGHT`] units).
    pub slot: usize,
    /// How much of it is in view: 0 out, 1 in (eased as the others slide).
    pub portion: f32,
}

/// One toast: what it shows, and what it wants.
#[derive(Debug, Clone)]
enum Toast {
    /// `AdvancementToast`.
    Advancement {
        display: Arc<Display>,
        wanted: Visibility,
    },
    /// `RecipeToast`: each recipe's station and result, in the order they came.
    Recipe {
        items: Vec<(Stack, Stack)>,
        last_changed: i64,
        changed: bool,
        wanted: Visibility,
        shown: usize,
    },
    /// `SystemToast`.
    System {
        id: SystemToastId,
        text: SystemText,
        last_changed: i64,
        changed: bool,
        force_hide: bool,
        wanted: Visibility,
    },
}

impl Toast {
    /// `Toast.update`: what the toast wants after `fully_visible_for` ms in full view.
    fn update(&mut self, fully_visible_for: i64, multiplier: f64) {
        match self {
            // AdvancementToast.java:31-39.
            Toast::Advancement { wanted, .. } => {
                *wanted = if fully_visible_for as f64 >= TOAST_DISPLAY_MS * multiplier {
                    Visibility::Hide
                } else {
                    Visibility::Show
                };
            }
            // RecipeToast.java:37-53.
            Toast::Recipe {
                items,
                last_changed,
                changed,
                wanted,
                shown,
            } => {
                if *changed {
                    *last_changed = fully_visible_for;
                    *changed = false;
                }
                let stayed = (fully_visible_for - *last_changed) as f64;
                *wanted = if items.is_empty() || stayed >= TOAST_DISPLAY_MS * multiplier {
                    Visibility::Hide
                } else {
                    Visibility::Show
                };
                let n = items.len().max(1);
                let each = (TOAST_DISPLAY_MS * multiplier / n as f64).max(1.0);
                *shown = ((fully_visible_for as f64 / each) as i64 % n as i64) as usize;
            }
            // SystemToast.java:65-74.
            Toast::System {
                id,
                last_changed,
                changed,
                force_hide,
                wanted,
                ..
            } => {
                if *changed {
                    *last_changed = fully_visible_for;
                    *changed = false;
                }
                let stayed = (fully_visible_for - *last_changed) as f64;
                *wanted = if !*force_hide && stayed < id.display_ms() * multiplier {
                    Visibility::Show
                } else {
                    Visibility::Hide
                };
            }
        }
    }

    /// A system toast with this id that still wants to show (`getToast`; one told to
    /// hide is on its way out, and a new one of the id is another toast).
    fn is_system(&self, of: SystemToastId) -> bool {
        matches!(self, Toast::System { id, force_hide: false, .. } if *id == of)
    }

    fn wanted(&self) -> Visibility {
        match self {
            Toast::Advancement { wanted, .. }
            | Toast::Recipe { wanted, .. }
            | Toast::System { wanted, .. } => *wanted,
        }
    }

    /// `getSoundEvent`: a challenge's toast plays the challenge sound.
    fn sound(&self) -> Option<ToastSound> {
        match self {
            Toast::Advancement { display, .. } if display.frame == AdvancementType::Challenge => {
                Some(ToastSound::ChallengeComplete)
            }
            _ => None,
        }
    }
}

/// `ToastManager.ToastInstance`: a toast in its slot, and how far it has slid.
#[derive(Debug, Clone)]
struct Instance {
    toast: Toast,
    slot: usize,
    slots: usize,
    animation_start: i64,
    became_fully_visible_at: i64,
    visibility: Visibility,
    fully_visible_for: i64,
    visible_portion: f32,
    finished: bool,
}

impl Instance {
    /// `resetToast`.
    fn new(toast: Toast, slot: usize, slots: usize) -> Instance {
        Instance {
            toast,
            slot,
            slots,
            animation_start: -1,
            became_fully_visible_at: -1,
            visibility: Visibility::Hide,
            fully_visible_for: 0,
            visible_portion: 0.0,
            finished: false,
        }
    }

    /// `calculateVisiblePortion`.
    fn visible_portion(&mut self, now: i64) {
        let p = ((now - self.animation_start) as f32 / TOAST_SLIDE_MS as f32).clamp(0.0, 1.0);
        let p = p * p;
        self.visible_portion = if self.visibility == Visibility::Hide {
            1.0 - p
        } else {
            p
        };
    }

    /// `ToastInstance.update` (ToastManager.java:225-249).
    fn update(&mut self, now: i64, multiplier: f64) {
        if self.animation_start == -1 {
            self.animation_start = now;
            self.visibility = Visibility::Show;
        }
        if self.visibility == Visibility::Show && now - self.animation_start <= TOAST_SLIDE_MS {
            self.became_fully_visible_at = now;
        }
        self.fully_visible_for = now - self.became_fully_visible_at;
        self.visible_portion(now);
        self.toast.update(self.fully_visible_for, multiplier);
        let wanted = self.toast.wanted();
        if wanted != self.visibility {
            self.animation_start =
                now - ((1.0 - self.visible_portion) * TOAST_SLIDE_MS as f32) as i32 as i64;
            self.visibility = wanted;
        }
        self.finished =
            self.visibility == Visibility::Hide && now - self.animation_start > TOAST_SLIDE_MS;
    }
}

/// What the toasts are drawn with.
#[allow(missing_debug_implementations)]
pub struct ToastDrawContext<'a> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
}

/// `ToastManager`, less the music's toast.
#[derive(Debug, Default)]
pub struct ToastManager {
    visible: Vec<Instance>,
    occupied: [bool; TOAST_SLOTS],
    queued: VecDeque<Toast>,
    /// Text laid out for the toasts.
    memory: HudMemory,
}

/// `advancements.toast.<type>`.
fn type_name(frame: AdvancementType) -> Arc<Tag> {
    static NAMES: LazyLock<[Arc<Tag>; 3]> = LazyLock::new(|| {
        [
            AdvancementType::Task,
            AdvancementType::Challenge,
            AdvancementType::Goal,
        ]
        .map(|t| translated(&format!("advancements.toast.{}", t.name())))
    });
    NAMES[frame as usize].clone()
}

fn translated(key: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Arc::new(Tag::Compound(c))
}

static RECIPE_TITLE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("recipe.toast.title"));
static RECIPE_DESCRIPTION: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated("recipe.toast.description"));

/// `ARGB.color(alpha, colour)`.
fn with_alpha(alpha: i32, colour: u32) -> u32 {
    ((alpha as u32 & 0xFF) << 24) | (colour & 0x00FF_FFFF)
}

/// `Mth.floor(Mth.clamp(v, 0, 1) * scale)`.
fn alpha_of(v: f32, scale: f32) -> i32 {
    (v.clamp(0.0, 1.0) * scale).floor() as i32
}

impl ToastManager {
    /// `addToast(new AdvancementToast(...))`.
    pub fn add_advancement(&mut self, display: Arc<Display>) {
        self.queued.push_back(Toast::Advancement {
            display,
            wanted: Visibility::Hide,
        });
    }

    /// `RecipeToast.addOrUpdate`: onto the recipe toast showing or waiting, else a new one.
    pub fn add_recipe(&mut self, station: Stack, result: Stack) {
        let found = self
            .visible
            .iter_mut()
            .map(|i| &mut i.toast)
            .chain(self.queued.iter_mut())
            .find(|t| matches!(t, Toast::Recipe { .. }));
        let toast = match found {
            Some(t) => t,
            None => {
                self.queued.push_back(Toast::Recipe {
                    items: Vec::new(),
                    last_changed: 0,
                    changed: false,
                    wanted: Visibility::Hide,
                    shown: 0,
                });
                self.queued.back_mut().expect("just pushed")
            }
        };
        if let Toast::Recipe { items, changed, .. } = toast {
            items.push((station, result));
            *changed = true;
        }
    }

    /// `SystemToast.add`: a new toast, even if one of the id shows.
    pub fn add_system(&mut self, id: SystemToastId, text: SystemText) {
        self.queued.push_back(Toast::System {
            id,
            text,
            last_changed: 0,
            changed: false,
            force_hide: false,
            wanted: Visibility::Hide,
        });
    }

    /// `SystemToast.addOrUpdate`: the toast of the id showing or waiting says this now
    /// and stays its time again from now (`reset`), else a new one.
    pub fn add_or_update_system(&mut self, id: SystemToastId, new: SystemText) {
        match self.system_mut(id) {
            Some(Toast::System { text, changed, .. }) => {
                *text = new;
                *changed = true;
            }
            _ => self.add_system(id, new),
        }
    }

    /// `SystemToast.forceHide`: the toast of the id goes.
    pub fn hide_system(&mut self, id: SystemToastId) {
        if let Some(Toast::System { force_hide, .. }) = self.system_mut(id) {
            *force_hide = true;
        }
    }

    /// `getToast(SystemToast.class, id)`: the visible first, then the waiting.
    fn system_mut(&mut self, id: SystemToastId) -> Option<&mut Toast> {
        self.visible
            .iter_mut()
            .map(|i| &mut i.toast)
            .chain(self.queued.iter_mut())
            .find(|t| t.is_system(id))
    }

    /// The system toasts in view, for the client to draw.
    pub fn system_toasts(&self) -> Vec<ShownSystemToast<'_>> {
        self.visible
            .iter()
            .filter(|t| !t.finished)
            .filter_map(|t| match &t.toast {
                Toast::System { text, .. } => Some(ShownSystemToast {
                    text,
                    slot: t.slot,
                    portion: t.visible_portion,
                }),
                _ => None,
            })
            .collect()
    }

    /// What every system toast showing or waiting says (tests).
    pub fn system_texts(&self) -> Vec<(SystemToastId, &SystemText)> {
        self.visible
            .iter()
            .map(|i| &i.toast)
            .chain(self.queued.iter())
            .filter_map(|t| match t {
                Toast::System { id, text, .. } => Some((*id, text)),
                _ => None,
            })
            .collect()
    }

    /// `clear` when a session ends (`Hud.onDisconnected`), but for the notices that
    /// are not the server's (packs that failed): vanilla raises the failed reload's
    /// after it clears, and here the session's end can be heard a frame after it.
    pub fn clear_session(&mut self) {
        let keep = |t: &Toast| matches!(t, Toast::System { id, .. } if !id.of_session());
        self.queued.retain(keep);
        self.visible.retain(|i| keep(&i.toast));
        self.occupied = [false; TOAST_SLOTS];
        for i in &self.visible {
            for s in &mut self.occupied[i.slot..i.slot + i.slots] {
                *s = true;
            }
        }
    }

    /// `clear`.
    pub fn clear(&mut self) {
        self.occupied = [false; TOAST_SLOTS];
        self.visible.clear();
        self.queued.clear();
    }

    /// Whether no toast shows or waits.
    pub fn is_empty(&self) -> bool {
        self.visible.is_empty() && self.queued.is_empty()
    }

    fn free_slots(&self) -> usize {
        self.occupied.iter().filter(|o| !**o).count()
    }

    /// `findFreeSlotsIndex`: the first run of `n` free slots.
    fn free_run(&self, n: usize) -> Option<usize> {
        if self.free_slots() < n {
            return None;
        }
        let mut run = 0;
        for (i, occupied) in self.occupied.iter().enumerate() {
            if *occupied {
                run = 0;
            } else {
                run += 1;
                if run == n {
                    return Some(i + 1 - run);
                }
            }
        }
        None
    }

    /// [`Self::update_measured`] with each system toast one slot tall.
    pub fn update(&mut self, now: i64, multiplier: f64) -> Vec<ToastSound> {
        self.update_measured(now, multiplier, &|_| 1)
    }

    /// `update` (each frame, `Gui.update`) at `now` ms: the toasts slide and come and
    /// go; what comes back is the sounds to play, in order. `multiplier` is the
    /// Notification Time option; `slots_of` says how many slots a system toast takes
    /// as it would be drawn now (`occcupiedSlotCount`, taken when it is placed).
    pub fn update_measured(
        &mut self,
        now: i64,
        multiplier: f64,
        slots_of: &dyn Fn(&SystemText) -> usize,
    ) -> Vec<ToastSound> {
        let mut sounds = Vec::new();
        let mut changed_sound = false;
        let occupied = &mut self.occupied;
        self.visible.retain_mut(|t| {
            let before = t.visibility;
            t.update(now, multiplier);
            if t.visibility != before && !changed_sound {
                changed_sound = true;
                sounds.push(t.visibility.sound());
            }
            if t.finished {
                for s in &mut occupied[t.slot..t.slot + t.slots] {
                    *s = false;
                }
                false
            } else {
                true
            }
        });
        if !self.queued.is_empty() && self.free_slots() > 0 {
            let mut played = Vec::new();
            let mut left = VecDeque::new();
            while let Some(toast) = self.queued.pop_front() {
                // `occcupiedSlotCount`: a system toast's from its lines (at most every
                // slot: vanilla's taller one would wait for ever), the others one.
                let n = match &toast {
                    Toast::System { text, .. } => slots_of(text).clamp(1, TOAST_SLOTS),
                    _ => 1,
                };
                let Some(slot) = self.free_run(n) else {
                    left.push_back(toast);
                    continue;
                };
                for s in &mut self.occupied[slot..slot + n] {
                    *s = true;
                }
                if let Some(sound) = toast.sound()
                    && !played.contains(&sound)
                {
                    played.push(sound);
                    sounds.push(sound);
                }
                self.visible.push(Instance::new(toast, slot, n));
            }
            self.queued = left;
        }
        sounds
    }

    /// The toasts' places (x, y) on a screen `width` wide, by slot, for tests.
    pub fn places(&self, width: i32) -> Vec<(i32, i32)> {
        self.visible
            .iter()
            .filter(|t| !t.finished)
            .map(|t| {
                (
                    toast_x(width, t.visible_portion),
                    t.slot as i32 * TOAST_HEIGHT,
                )
            })
            .collect()
    }

    /// `extractRenderState`: the toasts in a layer over whatever `layers` holds already
    /// (drawn last, `Gui.extractRenderState`), on a screen `size` large. The caller
    /// leaves it out while the HUD is hidden.
    pub fn draw(&mut self, layers: &mut DialogLayers, cx: &ToastDrawContext<'_>, size: [i32; 2]) {
        let drawn = |t: &&Instance| !t.finished && !matches!(t.toast, Toast::System { .. });
        if !self.visible.iter().any(|t| drawn(&t)) {
            return;
        }
        self.memory.begin();
        if !layers.shown {
            layers.size = size;
            layers.shown = true;
        }
        let width = layers.size[0];
        let sprites = &cx.sprites.advancement;
        // One layer for them all, as their places never overlap (each layer with items
        // clears the depth); only after words taller than their toast comes another.
        let mut new_layer = true;
        for t in self.visible.iter().filter(drawn) {
            let (x, y) = (
                toast_x(width, t.visible_portion),
                t.slot as i32 * TOAST_HEIGHT,
            );
            if std::mem::take(&mut new_layer) {
                layers.layer(None);
            }
            let (layout, stacks) = layers.current_and_stacks();
            let item = |stacks: &mut Vec<Stack>, stack: &Stack, ix: i32, iy: i32, squeeze| {
                if stack.is_empty() {
                    return None;
                }
                let slot = stacks.len();
                stacks.push(stack.clone());
                Some(HudItem {
                    slot,
                    x: x + ix,
                    y: y + iy,
                    squeeze,
                    z: 0.0,
                    owner: HudItemOwner::Nobody,
                })
            };
            match &t.toast {
                // AdvancementToast.java:52-85.
                Toast::Advancement { display, .. } => {
                    layout.under.blit(
                        &sprites.toast_advancement,
                        cx.sprites.texture,
                        x,
                        y,
                        TOAST_WIDTH,
                        TOAST_HEIGHT,
                        WHITE,
                    );
                    let lines =
                        self.memory
                            .lines(&display.title, Wrap::Split(125), cx.font, cx.lang);
                    let title_colour = if display.frame == AdvancementType::Challenge {
                        0xFFFF_88FF
                    } else {
                        0xFFFF_FF00
                    };
                    let name = self.memory.lines(
                        &type_name(display.frame),
                        Wrap::Single,
                        cx.font,
                        cx.lang,
                    )[0]
                    .clone();
                    let shown = t.fully_visible_for;
                    if lines.len() == 1 {
                        layout.styled(&name, [0, 0], 1, x + 30, y + 7, title_colour, false);
                        layout.styled(&lines[0], [0, 0], 1, x + 30, y + 18, WHITE, false);
                    } else if shown < 1500 {
                        let alpha = alpha_of((1500 - shown) as f32 / 300.0, 255.0);
                        layout.styled(
                            &name,
                            [0, 0],
                            1,
                            x + 30,
                            y + 11,
                            with_alpha(alpha, title_colour),
                            false,
                        );
                    } else {
                        let alpha = alpha_of((shown - 1500) as f32 / 300.0, 252.0);
                        let text_height = lines.len() as i32 * 9;
                        new_layer = text_height > TOAST_HEIGHT;
                        let mut ly = TOAST_HEIGHT / 2 - text_height / 2;
                        for line in lines.iter() {
                            layout.styled(
                                line,
                                [0, 0],
                                1,
                                x + 30,
                                y + ly,
                                with_alpha(alpha, WHITE),
                                false,
                            );
                            ly += 9;
                        }
                    }
                    if let Some(i) = item(stacks, &display.icon, 8, 8, None) {
                        layout.items.push(i);
                    }
                }
                // RecipeToast.java:56-68.
                Toast::Recipe { items, shown, .. } => {
                    layout.under.blit(
                        &sprites.toast_recipe,
                        cx.sprites.texture,
                        x,
                        y,
                        TOAST_WIDTH,
                        TOAST_HEIGHT,
                        WHITE,
                    );
                    let title = self
                        .memory
                        .lines(&RECIPE_TITLE, Wrap::Single, cx.font, cx.lang)[0]
                        .clone();
                    let description =
                        self.memory
                            .lines(&RECIPE_DESCRIPTION, Wrap::Single, cx.font, cx.lang)[0]
                            .clone();
                    layout.styled(&title, [0, 0], 1, x + 30, y + 7, 0xFF50_0050, false);
                    layout.styled(&description, [0, 0], 1, x + 30, y + 18, 0xFF00_0000, false);
                    if let Some((station, result)) = items.get(*shown) {
                        // The station at 0.6 times the size from (3, 3) in the scaled pose:
                        // (1.8, 1.8); the squeeze is about the item's (8, 12), so (-1, -3)
                        // puts it at (2.2, 1.8).
                        if let Some(i) = item(stacks, station, -1, -3, Some([0.6, 0.6])) {
                            layout.items.push(i);
                        }
                        if let Some(i) = item(stacks, result, 8, 8, None) {
                            layout.items.push(i);
                        }
                    }
                }
                // (Drawn by the client: `system_toasts`.)
                Toast::System { .. } => {}
            }
        }
    }
}

/// `Toast.xPos`, to a whole unit: the screen's width less the part showing.
fn toast_x(width: i32, portion: f32) -> i32 {
    (width as f32 - TOAST_WIDTH as f32 * portion).floor() as i32
}

#[cfg(test)]
mod tests {
    use ruthenium_assets::font::Glyph;
    use ruthenium_assets::meta::GuiScaling;

    use super::*;
    use crate::draw::SpriteInfo;
    use crate::hud::dialog::DialogLayer;

    fn display(frame: AdvancementType) -> Arc<Display> {
        Arc::new(Display {
            title: Arc::new(Tag::String("t".into())),
            description: Arc::new(Tag::String("d".into())),
            icon: Stack::empty(),
            frame,
            background: None,
            show_toast: true,
            hidden: false,
        })
    }

    /// One toast through vanilla's numbers: it comes in at the next update with
    /// `ui.toast.in`, slides 600 ms (`p²`), stays 5000 ms in full view, slides out with
    /// `ui.toast.out` and frees its slot after 600 ms more.
    #[test]
    fn a_toast_slides_in_stays_five_seconds_and_slides_out() {
        let mut m = ToastManager::default();
        m.add_advancement(display(AdvancementType::Task));
        // The update that places it plays nothing (a task has no sound of its own).
        assert_eq!(m.update(1000, 1.0), []);
        assert_eq!(m.places(400), [(400, 0)], "placed, not updated yet");
        // Its first update: shown, the slide starts.
        assert_eq!(m.update(1010, 1.0), [ToastSound::In]);
        assert_eq!(m.places(400), [(400, 0)]);
        // Half way: (0.5)² of it.
        m.update(1310, 1.0);
        assert_eq!(m.places(400), [(360, 0)]);
        m.update(1610, 1.0);
        assert_eq!(m.places(400), [(240, 0)]);
        // In full view from 1610 (the last update within 600 ms of the start); 5000 ms
        // later it wants out.
        assert_eq!(m.update(6609, 1.0), []);
        assert_eq!(m.places(400), [(240, 0)]);
        assert_eq!(m.update(6610, 1.0), [ToastSound::Out]);
        // Out from full view: the slide starts now.
        m.update(6910, 1.0);
        assert_eq!(m.places(400), [(280, 0)], "1 - (0.5)² of it");
        m.update(7210, 1.0);
        assert_eq!(m.places(400), [(400, 0)]);
        assert!(!m.is_empty());
        m.update(7211, 1.0);
        assert!(m.is_empty(), "finished 600 ms after the slide out began");
        // The Notification Time option stretches the stay.
        let mut m = ToastManager::default();
        m.add_advancement(display(AdvancementType::Task));
        m.update(0, 2.0);
        m.update(0, 2.0);
        m.update(600, 2.0);
        assert_eq!(m.update(10_599, 2.0), []);
        assert_eq!(m.update(10_600, 2.0), [ToastSound::Out]);
    }

    /// Toasts are drawn in one layer, over what is there already; only over words taller
    /// than their toast do the ones after it lie in a layer of their own.
    #[test]
    fn toasts_share_a_layer_unless_words_go_past_their_toast() {
        let sprites = HudSprites::with(7, |_| SpriteInfo {
            uv: [0.0, 0.0, 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::Stretch,
        });
        let font = Font::of_glyphs(('a'..='z').map(|c| (c, Glyph::MISSING)));
        let cx = ToastDrawContext {
            sprites: &sprites,
            font: &font,
            lang: &(),
        };
        let icon = |item| Stack {
            item,
            count: 1,
            ..Stack::empty()
        };
        let mut layers = DialogLayers::default();
        // Each layer the toasts drew: where its icons are.
        let mut drawn = |lines: usize, at: i64| {
            let mut m = ToastManager::default();
            m.add_advancement(Arc::new(Display {
                title: Arc::new(Tag::String("a".repeat(20 * lines))),
                icon: icon(1),
                ..(*display(AdvancementType::Task)).clone()
            }));
            m.add_recipe(icon(2), icon(3));
            m.add_advancement(Arc::new(Display {
                icon: icon(4),
                ..(*display(AdvancementType::Goal)).clone()
            }));
            for now in [0, 0, 600, 600 + at] {
                m.update(now, 1.0);
            }
            layers.begin();
            layers.layer(None);
            m.draw(&mut layers, &cx, [400, 300]);
            assert_eq!(layers.stacks.len(), 4);
            let toasts = &layers.layers()[1..];
            let icons = |l: &DialogLayer| l.layout.items.iter().map(|i| i.y).collect();
            toasts.iter().map(icons).collect::<Vec<Vec<i32>>>()
        };
        assert_eq!(drawn(1, 0), [[8, 29, 40, 72]]);
        assert_eq!(drawn(3, 2000), [[8, 29, 40, 72]]);
        // (Its kind shows first, one line.)
        assert_eq!(drawn(4, 0), [[8, 29, 40, 72]]);
        assert_eq!(drawn(4, 2000), [vec![8], vec![29, 40, 72]]);
    }

    /// Five slots, first free first; one visibility sound an update; a challenge's sound
    /// once an update however many come.
    #[test]
    fn slots_fill_in_order_and_sounds_play_once_an_update() {
        let mut m = ToastManager::default();
        for _ in 0..3 {
            m.add_advancement(display(AdvancementType::Challenge));
        }
        for _ in 0..4 {
            m.add_advancement(display(AdvancementType::Goal));
        }
        assert_eq!(m.update(0, 1.0), [ToastSound::ChallengeComplete]);
        assert_eq!(m.visible.len(), 5);
        assert_eq!(m.queued.len(), 2);
        let slots: Vec<usize> = m.visible.iter().map(|t| t.slot).collect();
        assert_eq!(slots, [0, 1, 2, 3, 4]);
        // Five change visibility at once: one sound.
        assert_eq!(m.update(1, 1.0), [ToastSound::In]);
        m.update(601, 1.0);
        m.update(5601, 1.0);
        // All five out, and finished 600 ms on; the two waiting take slots 0 and 1.
        m.update(6202, 1.0);
        let slots: Vec<usize> = m.visible.iter().map(|t| t.slot).collect();
        assert_eq!(slots, [0, 1]);
        assert!(m.queued.is_empty());
        m.clear();
        assert!(m.is_empty() && m.free_slots() == TOAST_SLOTS);
    }

    fn system(title: &str) -> SystemText {
        SystemText {
            title: title.into(),
            message: None,
        }
    }

    /// `SystemToast`: it stays its id's time from when it last changed; `addOrUpdate`
    /// changes the one showing and starts its stay again, `add` makes another;
    /// `forceHide` sends it out, and the id's next is a new toast; it takes the slots
    /// its lines need, and the toasts after it stack under it.
    #[test]
    fn system_toasts_stay_their_time_change_in_place_and_take_their_slots() {
        let mut m = ToastManager::default();
        let tall = |t: &SystemText| if t.title == "tall" { 2 } else { 1 };
        m.add_system(SystemToastId::UnsecureServerWarning, system("tall"));
        m.add_advancement(display(AdvancementType::Task));
        m.update_measured(0, 1.0, &tall);
        assert_eq!(m.update_measured(0, 1.0, &tall), [ToastSound::In]);
        let slots: Vec<(usize, usize)> = m.visible.iter().map(|t| (t.slot, t.slots)).collect();
        assert_eq!(slots, [(0, 2), (2, 1)]);
        m.update_measured(600, 1.0, &tall);
        // Ten seconds for the warning; the advancement's five are over first.
        m.update_measured(5600, 1.0, &tall);
        m.update_measured(6201, 1.0, &tall);
        assert_eq!(m.visible.len(), 1);
        assert_eq!(m.system_toasts()[0].portion, 1.0);
        m.update_measured(10_599, 1.0, &tall);
        assert_eq!(m.system_toasts()[0].portion, 1.0);
        assert_eq!(m.update_measured(10_600, 1.0, &tall), [ToastSound::Out]);

        let mut m = ToastManager::default();
        let id = SystemToastId::PackDownload;
        m.add_or_update_system(id, system("1/2"));
        m.add_or_update_system(id, system("2/2"));
        assert_eq!(m.system_texts(), [(id, &system("2/2"))]);
        m.update(0, 1.0);
        m.update(0, 1.0);
        m.update(600, 1.0);
        // Changed at 4000 ms in full view: five seconds more from there.
        m.update(4600, 1.0);
        m.add_or_update_system(id, system("failed"));
        m.update(4601, 1.0);
        assert_eq!(m.update(9599, 1.0), []);
        assert_eq!(m.update(9601, 1.0), [ToastSound::Out]);
        // Told to go: out at once, and a new one of the id is another toast.
        let mut m = ToastManager::default();
        m.add_or_update_system(id, system("a"));
        m.update(0, 1.0);
        m.update(0, 1.0);
        m.hide_system(id);
        assert_eq!(m.update(1, 1.0), [ToastSound::Out]);
        m.add_or_update_system(id, system("b"));
        assert_eq!(m.system_texts().len(), 2);
        // `add` makes another even while one shows.
        m.add_system(SystemToastId::PackCopyFailure, system("c"));
        m.add_system(SystemToastId::PackCopyFailure, system("c"));
        assert_eq!(m.system_texts().len(), 4);
        // The session's end takes the server's notices and keeps the rest, in their slots.
        m.add_or_update_system(SystemToastId::PackLoadFailure, system("d"));
        m.add_advancement(display(AdvancementType::Goal));
        m.update(2, 1.0);
        m.clear_session();
        let kept: Vec<&str> = m
            .system_texts()
            .iter()
            .map(|(_, t)| t.title.as_str())
            .collect();
        assert_eq!(kept, ["c", "c", "d"]);
        assert_eq!(m.free_slots(), TOAST_SLOTS - m.visible.len());
        assert!(
            m.visible
                .iter()
                .all(|t| matches!(t.toast, Toast::System { .. }))
        );
    }

    /// `RecipeToast.addOrUpdate`: a second recipe joins the toast that shows and starts
    /// its stay again; the recipes take turns over the stay.
    #[test]
    fn recipes_join_one_toast_and_take_turns() {
        let mut m = ToastManager::default();
        let stack = |item| Stack {
            item,
            count: 1,
            ..Stack::empty()
        };
        m.add_recipe(stack(1), stack(2));
        m.add_recipe(stack(1), stack(3));
        assert_eq!(m.queued.len(), 1);
        m.update(0, 1.0);
        m.update(0, 1.0);
        m.update(600, 1.0);
        let shown = |m: &ToastManager| match &m.visible[0].toast {
            Toast::Recipe { shown, items, .. } => (*shown, items.len()),
            _ => unreachable!(),
        };
        // 5000 / 2 ms each.
        assert_eq!(shown(&m), (0, 2));
        m.update(600 + 2500, 1.0);
        assert_eq!(shown(&m), (1, 2));
        // A third at 4000 ms in full view: its stay starts again from there.
        m.update(600 + 4000, 1.0);
        m.add_recipe(stack(1), stack(4));
        m.update(600 + 4001, 1.0);
        assert_eq!(m.update(600 + 9000, 1.0), []);
        assert_eq!(m.update(600 + 9001, 1.0), [ToastSound::Out]);
    }
}
