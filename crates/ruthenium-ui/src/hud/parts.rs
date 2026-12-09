//! The game's own HUD parts (the chat, the boss bars, the player list and the sidebar) as
//! Ruthenium's modules move and change them.
//!
//! A part's module is placed by the HUD editor as any module is, but what it shows is
//! the game's own part, laid out by [`super::HudLayout`] as vanilla lays it out and then
//! moved, as a whole, to where the module stands and made as large as the module is
//! ([`HudLayout::part_move`]). The client says where through [`HudParts`], in the
//! frame's [`super::HudExtras`]; a part no module places is drawn exactly as vanilla
//! draws it, and one whose module is off ([`PartsOff`]) is not drawn. The layout says
//! back how large each part was ([`PartsShown`]): that is the size of its module.

use super::HudLayout;

/// Where a module puts one of the game's HUD parts: as a module's placement says (an
/// anchor and an offset from it), worked out against the part's size in this frame, so
/// a part that grows grows away from its anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartPlace {
    /// How far across and down the screen the anchor is, and the part's own point that
    /// stands there: 0, a half or 1 each.
    pub unit: [f32; 2],
    /// From the anchor to the part's point, in GUI units.
    pub offset: [f32; 2],
    /// How many times its size the part is drawn.
    pub scale: f32,
}

impl PartPlace {
    /// The top left corner of a part `size` large (at a scale of 1) on a screen of
    /// `screen`: as the modules' layout places a module, kept on the screen and on whole
    /// pixels at `px` pixels a unit.
    pub fn origin(&self, size: [f32; 2], screen: [f32; 2], px: f32) -> [f32; 2] {
        let pixel = |v: f32| if px > 0.0 { (v * px).round() / px } else { v };
        std::array::from_fn(|i| {
            let u = self.unit[i];
            let length = size[i] * self.scale;
            let at = screen[i] * u + self.offset[i] - u * length;
            pixel(at.clamp(0.0, (screen[i] - length).max(0.0)))
        })
    }
}

/// Timestamps before the chat's messages, in local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatStamps {
    #[default]
    Off,
    /// `[HH:MM]`.
    Minutes,
    /// `[HH:MM:SS]`.
    Seconds,
}

/// The chat as its module has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChatPart {
    /// Where it stands; `None`: where the game puts it, as large.
    pub place: Option<PartPlace>,
    pub stamps: ChatStamps,
    /// The local time's offset from UTC, in seconds, for the stamps.
    pub utc_offset: i32,
    /// How strong its ground is (0 to 1) instead of the Text Background Opacity option.
    pub background: Option<f32>,
    /// Lines kept to scroll back through (vanilla: 100).
    pub lines: usize,
}

/// The boss bars as their module has them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BossPart {
    pub place: Option<PartPlace>,
}

/// How the player list shows each player's latency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListPing {
    /// The game's bars.
    #[default]
    Bars,
    /// In milliseconds, coloured by the bars' steps.
    Number,
    /// The number beside the bars.
    Both,
}

/// The player list as its module has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListPart {
    pub place: Option<PartPlace>,
    pub ping: ListPing,
    /// The players' faces show where the game shows them (the server checks accounts).
    pub heads: bool,
    /// Rows in a column before the next one begins (vanilla: 20).
    pub rows: i32,
}

/// The sidebar (the objective the scoreboard shows at the right) as its module has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarPart {
    pub place: Option<PartPlace>,
    /// The scores written as numbers show (what a server writes there in words, a
    /// fixed number format's, shows either way).
    pub numbers: bool,
    /// The objective's name shows over the lines, on its own ground.
    pub title: bool,
    /// How strong the lines' ground is (0 to 1; the title's a tenth more), instead of the
    /// game's (`Options.getBackgroundColor(0.3F)` and `(0.4F)`: Text Background Opacity
    /// where Text Background is Everywhere); `None`: the game's.
    pub background: Option<f32>,
    /// The words have the shadow the game's sidebar does not.
    pub shadow: bool,
}

/// The action bar (the server's overlay message over the hotbar) as its module has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActionBarPart {
    pub place: Option<PartPlace>,
    /// How strong its own ground is (0 to 1; 0: none); `None`: the game's
    /// (`textWithBackdrop`: none, or Text Background Opacity's where Text Background is
    /// Everywhere).
    pub background: Option<f32>,
    /// Text shadow (vanilla: true).
    pub shadow: bool,
}

/// The title and subtitle as their module has them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitlePart {
    pub place: Option<PartPlace>,
    /// Whether the subtitle under the title shows (vanilla: true).
    pub subtitle: bool,
    /// Text shadow (vanilla: true).
    pub shadow: bool,
}

/// The game's parts whose modules are off: they are not drawn. (An open chat still
/// shows its lines: the player reads and types there.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PartsOff {
    pub chat: bool,
    pub bosses: bool,
    pub list: bool,
    pub sidebar: bool,
    pub action_bar: bool,
    pub title: bool,
}

impl PartsOff {
    fn any(&self) -> bool {
        self.chat || self.bosses || self.list || self.sidebar || self.action_bar || self.title
    }
}

/// Which of the game's parts modules place, and how; a part that is `None` is the
/// game's own, unless [`Self::off`] says it is not drawn at all.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HudParts {
    pub chat: Option<ChatPart>,
    pub bosses: Option<BossPart>,
    pub list: Option<ListPart>,
    pub sidebar: Option<SidebarPart>,
    pub action_bar: Option<ActionBarPart>,
    pub title: Option<TitlePart>,
    pub off: PartsOff,
    /// Pixels to a GUI unit, which a moved part starts on.
    pub px: f32,
}

impl HudParts {
    /// Whether a module places or hides any part.
    pub fn any(&self) -> bool {
        self.chat.is_some()
            || self.bosses.is_some()
            || self.list.is_some()
            || self.sidebar.is_some()
            || self.action_bar.is_some()
            || self.title.is_some()
            || self.off.any()
    }
}

/// Boxes (`x, y, w, h` in GUI units) of the game's own non-module HUD parts as last laid
/// out (`None`: not drawn this frame), so the HUD editor can snap modules against them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VanillaParts {
    /// The nine-slot hotbar.
    pub hotbar: Option<[f32; 4]>,
    /// The off-hand slot beside the hotbar.
    pub offhand: Option<[f32; 4]>,
    /// The player's rows of hearts (at their unshaken base).
    pub health: Option<[f32; 4]>,
    /// The armour icons over the hearts.
    pub armour: Option<[f32; 4]>,
    /// The food icons over the hotbar's right end.
    pub food: Option<[f32; 4]>,
    /// A mount's rows of hearts, in the food's place.
    pub vehicle_health: Option<[f32; 4]>,
    /// The air bubbles over the food or mount hearts.
    pub air: Option<[f32; 4]>,
    /// The experience bar above the hotbar.
    pub experience: Option<[f32; 4]>,
    /// The status effect icons in the top-right corner.
    pub effects: Option<[f32; 4]>,
}

impl VanillaParts {
    /// Every box drawn this frame with a positive width and height.
    pub fn rects(&self) -> impl Iterator<Item = [f32; 4]> {
        [
            self.hotbar,
            self.offhand,
            self.health,
            self.armour,
            self.food,
            self.vehicle_health,
            self.air,
            self.experience,
            self.effects,
        ]
        .into_iter()
        .flatten()
        .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0)
    }
}

/// How large each of the game's parts was when last laid out, in GUI units, before a
/// module made it larger or smaller (`None`: it was not drawn).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PartsShown {
    /// The room for the chat's lines (ten unless it is typed in), whether or not any
    /// show, and whether any did.
    pub chat: Option<[f32; 2]>,
    pub chat_lines: bool,
    /// The boss bars with their names.
    pub bosses: Option<[f32; 2]>,
    /// The player list from its header's ground to its footer's.
    pub list: Option<[f32; 2]>,
    /// The sidebar from its title's ground to its last line's: where it was drawn
    /// before a module moved it, and how large (`x, y, w, h`; vanilla's place depends
    /// on how many lines it has, so its module stands there until it is moved).
    pub sidebar: Option<[f32; 4]>,
    /// The action bar's box.
    pub action_bar: Option<[f32; 2]>,
    /// The title (and subtitle, when shown) box.
    pub title: Option<[f32; 2]>,
    /// Non-module vanilla HUD parts drawn this frame, as snap targets for the HUD editor.
    pub vanilla: VanillaParts,
}

/// Where a part's drawing begins in the layout's lists.
#[derive(Debug, Clone, Copy)]
pub(super) struct PartMark {
    over: usize,
    texts: usize,
    faces: usize,
}

impl HudLayout {
    /// What is laid out from now on is a part's.
    pub(super) fn part_mark(&self) -> PartMark {
        PartMark {
            over: self.over.quads().len(),
            texts: self.texts_used,
            faces: self.faces.len(),
        }
    }

    /// Moves what was laid out since `mark`, a part whose box is `from` (`x, y, w, h`
    /// where the game puts it), to where `place` puts a box that large on `screen`,
    /// `place.scale` times as large.
    pub(super) fn part_move(
        &mut self,
        mark: PartMark,
        from: [f32; 4],
        place: &PartPlace,
        screen: [f32; 2],
        px: f32,
    ) {
        let [x, y, w, h] = from;
        let to = place.origin([w, h], screen, px);
        let s = place.scale;
        let map = |v: f32, axis: usize| to[axis] + (v - [x, y][axis]) * s;
        for q in &mut self.over.quads_mut()[mark.over..] {
            q.place([x, y], to, s);
        }
        for t in &mut self.texts[mark.texts..self.texts_used] {
            (t.x, t.y) = (map(t.x, 0), map(t.y, 1));
            t.scale *= s;
        }
        for f in &mut self.faces[mark.faces..] {
            (f.x, f.y) = (map(f.x, 0), map(f.y, 1));
            f.size *= s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_grows_away_from_its_anchor_and_stays_on_the_screen() {
        let screen = [480.0, 270.0];
        // The top's middle, four units down: the middle of the part's top edge there.
        let top = PartPlace {
            unit: [0.5, 0.0],
            offset: [0.0, 4.0],
            scale: 1.0,
        };
        assert_eq!(top.origin([182.0, 14.0], screen, 2.0), [149.0, 4.0]);
        assert_eq!(top.origin([200.0, 33.0], screen, 2.0), [140.0, 4.0]);
        // Twice as large from the lower left corner: its lower left corner stays.
        let corner = PartPlace {
            unit: [0.0, 1.0],
            offset: [2.0, -40.0],
            scale: 2.0,
        };
        assert_eq!(corner.origin([100.0, 90.0], screen, 2.0), [2.0, 50.0]);
        // Off the screen, it is moved onto it; on whole pixels (halves at two a unit).
        let off = PartPlace {
            unit: [0.0, 0.0],
            offset: [470.3, -9.0],
            scale: 1.0,
        };
        assert_eq!(off.origin([40.0, 12.0], screen, 2.0), [440.0, 0.0]);
        let near = PartPlace {
            offset: [10.3, 7.6],
            ..off
        };
        assert_eq!(near.origin([40.0, 12.0], screen, 2.0), [10.5, 7.5]);
        assert_eq!(
            near.origin([40.0, 12.0], screen, 3.0),
            [31.0 / 3.0, 23.0 / 3.0]
        );
    }
}
