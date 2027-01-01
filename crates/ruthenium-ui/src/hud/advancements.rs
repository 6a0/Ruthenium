//! The advancements screen (`AdvancementsScreen`, AdvancementsScreen.java:33-308): the
//! window, a tab for each root with a background (`AdvancementTab`,
//! AdvancementTab.java:22-237; `AdvancementTabType`, AdvancementTabType.java:9-162), each
//! tab's advancements (`AdvancementWidget`, AdvancementWidget.java:26-334) joined by
//! lines over the tab's tiled background, dragged and scrolled about, and the hovered
//! one's box. The client's selected tab (`ClientAdvancements.selectedTab`) outlives the
//! screen: [`AdvancementTabChoice`].

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_assets::meta::GuiScaling;
use ruthenium_protocol::advancement::{AdvancementType, SeenAdvancements};
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::Lang;
use ruthenium_protocol::text::nick::NickSwap;
use ruthenium_sim::advancements::{AdvancementsView, Display, ProgressView};
use ruthenium_sim::item::Stack;

use super::dialog::{DialogLayers, UiEvent, clip_quad, item_shows};
use super::text::{HudMemory, TextLine, Wrap};
use super::{HudItem, HudItemOwner, HudLayout, HudSprites, WHITE};
use crate::{DrawList, SpriteInfo};

/// `WINDOW_WIDTH`, `WINDOW_HEIGHT`, `WINDOW_INSIDE_X`, `WINDOW_INSIDE_Y`,
/// `WINDOW_INSIDE_WIDTH`, `WINDOW_INSIDE_HEIGHT`, `WINDOW_TITLE_X`, `WINDOW_TITLE_Y`.
pub const ADVANCEMENT_WINDOW: [i32; 2] = [252, 140];
pub const ADVANCEMENT_INSIDE: [i32; 4] = [9, 18, 234, 113];
const TITLE_AT: [i32; 2] = [8, 6];
/// `SCROLL_SPEED`.
const SCROLL_SPEED: f64 = 16.0;
/// The window's title colour (`-12566464`).
const WINDOW_TITLE_COLOUR: u32 = 0xFF40_4040;
/// `AdvancementWidget`'s description colour (`-16711936`).
const DESCRIPTION_COLOUR: u32 = 0xFF00_FF00;
/// `TEST_SPLIT_OFFSETS`.
const SPLIT_OFFSETS: [i32; 5] = [0, 10, -10, 25, -25];
/// The left mouse button in SDL's numbering (`InputConstants.MOUSE_BUTTON_LEFT`).
const LEFT: u8 = 1;

/// The screens' pictures this screen draws from, by the name they are kept under: the
/// window (`textures/gui/advancements/window.png`) and vanilla's tab backgrounds.
pub const ADVANCEMENT_PICTURES: [&str; 6] = [
    "advancements/window",
    "advancements/backgrounds/stone",
    "advancements/backgrounds/nether",
    "advancements/backgrounds/end",
    "advancements/backgrounds/adventure",
    "advancements/backgrounds/husbandry",
];

/// The name a tab's background (`minecraft:gui/advancements/backgrounds/stone`, a
/// `ClientAsset`'s id) is kept under among the screens' pictures, if it is a vanilla
/// one.
pub fn advancement_background_name(id: &str) -> Option<&str> {
    let name = id.strip_prefix("minecraft:gui/")?;
    ADVANCEMENT_PICTURES[1..].contains(&name).then_some(name)
}

/// The pictures as the renderer has them: the window's, and the backgrounds' by name.
#[derive(Debug, Clone, Default)]
pub struct AdvancementTextures {
    pub window: Option<u32>,
    pub backgrounds: Vec<(String, u32)>,
}

impl AdvancementTextures {
    fn background(&self, id: &str) -> Option<u32> {
        let name = advancement_background_name(id)?;
        self.backgrounds
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| *t)
    }
}

/// The screen's sprites and the toasts'.
#[derive(Debug, Clone)]
pub(crate) struct AdvancementSprites {
    /// By [`AdvancementTabType`], unselected then selected, first, middle, last.
    tabs: [[[SpriteInfo; 3]; 2]; 4],
    /// By [`AdvancementType`], obtained then not (`AdvancementWidgetType`).
    frames: [[SpriteInfo; 2]; 3],
    /// Obtained, not.
    boxes: [SpriteInfo; 2],
    title_box: SpriteInfo,
    pub(super) toast_advancement: SpriteInfo,
    pub(super) toast_recipe: SpriteInfo,
}

impl AdvancementSprites {
    pub(super) fn with(s: &impl Fn(&str) -> SpriteInfo) -> AdvancementSprites {
        let tab = |kind: &str, ends: [&str; 2], selected: &str| {
            [ends[0], "middle", ends[1]]
                .map(|p| s(&format!("advancements/tab_{kind}_{p}{selected}")))
        };
        let tabs = |kind, ends| [tab(kind, ends, ""), tab(kind, ends, "_selected")];
        AdvancementSprites {
            tabs: [
                tabs("above", ["left", "right"]),
                tabs("below", ["left", "right"]),
                tabs("left", ["top", "bottom"]),
                tabs("right", ["top", "bottom"]),
            ],
            frames: ["task", "challenge", "goal"].map(|t| {
                ["obtained", "unobtained"].map(|o| s(&format!("advancements/{t}_frame_{o}")))
            }),
            boxes: ["obtained", "unobtained"].map(|o| s(&format!("advancements/box_{o}"))),
            title_box: s("advancements/title_box"),
            toast_advancement: s("toast/advancement"),
            toast_recipe: s("toast/recipe"),
        }
    }
}

/// `AdvancementTabType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvancementTabType {
    Above,
    Below,
    Left,
    Right,
}

impl AdvancementTabType {
    pub const ALL: [AdvancementTabType; 4] = [
        AdvancementTabType::Above,
        AdvancementTabType::Below,
        AdvancementTabType::Left,
        AdvancementTabType::Right,
    ];

    /// `getWidth`, `getHeight`.
    pub fn size(self) -> [i32; 2] {
        match self {
            AdvancementTabType::Above | AdvancementTabType::Below => [28, 32],
            _ => [32, 28],
        }
    }

    /// `getMax`.
    pub fn max(self) -> usize {
        match self {
            AdvancementTabType::Above | AdvancementTabType::Below => 8,
            _ => 5,
        }
    }

    /// `getX`, `getY`: from the window's corner.
    pub fn at(self, index: usize) -> [i32; 2] {
        let [w, h] = self.size();
        let i = index as i32;
        match self {
            AdvancementTabType::Above => [(w + 4) * i, -h + 4],
            AdvancementTabType::Below => [(w + 4) * i, 136],
            AdvancementTabType::Left => [-w + 4, h * i],
            AdvancementTabType::Right => [248, h * i],
        }
    }

    /// `extractIcon`'s offset from the tab's corner.
    pub fn icon_at(self, index: usize) -> [i32; 2] {
        let [x, y] = self.at(index);
        let [dx, dy] = match self {
            AdvancementTabType::Above => [6, 9],
            AdvancementTabType::Below => [6, 6],
            AdvancementTabType::Left => [10, 5],
            AdvancementTabType::Right => [6, 5],
        };
        [x + dx, y + dy]
    }

    /// `isMouseOver`: strictly inside, the window's corner at `(xo, yo)`.
    pub fn is_mouse_over(self, xo: i32, yo: i32, index: usize, mx: f64, my: f64) -> bool {
        let [x, y] = self.at(index);
        let (x, y) = (f64::from(xo + x), f64::from(yo + y));
        let [w, h] = self.size().map(f64::from);
        mx > x && mx < x + w && my > y && my < y + h
    }

    /// `extractRenderState`'s sprite: the first, the last or one between.
    fn sprite(self, index: usize) -> usize {
        if index == 0 {
            0
        } else if index == self.max() - 1 {
            2
        } else {
            1
        }
    }

    /// `AdvancementTab.create`'s choice: the type and the index in it of the
    /// `index`th tab, none past the 26th.
    pub fn of(mut index: usize) -> Option<(AdvancementTabType, usize)> {
        for t in AdvancementTabType::ALL {
            if index < t.max() {
                return Some((t, index));
            }
            index -= t.max();
        }
        None
    }
}

/// What the screen asks of its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvancementOutcome {
    /// `ServerboundSeenAdvancementsPacket`.
    Seen(SeenAdvancements),
    /// A button's click sound.
    Click,
    /// The screen closes (Done).
    Close,
}

/// `ClientAdvancements.selectedTab`: the tab the client has selected (its root's id),
/// open screen or not.
#[derive(Debug, Clone, Default)]
pub struct AdvancementTabChoice {
    selected: Option<Arc<str>>,
}

impl AdvancementTabChoice {
    pub fn selected(&self) -> Option<&Arc<str>> {
        self.selected.as_ref()
    }

    /// `setSelectedTab`: tells the server of a tab if asked, and the screen (the
    /// listener) of a change.
    pub fn set(
        &mut self,
        tab: Option<Arc<str>>,
        tell_server: bool,
        screen: Option<&mut AdvancementsScreen>,
        out: &mut Vec<AdvancementOutcome>,
    ) {
        if tell_server && let Some(t) = &tab {
            out.push(AdvancementOutcome::Seen(SeenAdvancements::OpenedTab(
                t.to_string(),
            )));
        }
        if self.selected != tab {
            self.selected = tab;
            if let Some(s) = screen {
                s.selected_changed(self.selected.as_deref());
            }
        }
    }
}

/// `AdvancementWidget`.
#[derive(Debug, Clone)]
struct Widget {
    id: Arc<str>,
    display: Arc<Display>,
    /// `Mth.floor(node.x * 28)`, `Mth.floor(node.y * 27)`.
    x: i32,
    y: i32,
    /// `requirements().size()`.
    requirements: usize,
    parent: Option<usize>,
    children: Vec<usize>,
    progress: Option<ProgressView>,
    /// The description in the type's colour (`ComponentUtils.mergeStyles`).
    description: Arc<Tag>,
}

impl Widget {
    fn new(id: Arc<str>, display: Arc<Display>, x: f32, y: f32, requirements: usize) -> Widget {
        let mut c = Compound::new();
        c.put("text", Tag::String(String::new()));
        c.put("color", Tag::String(display.frame.chat_colour().into()));
        c.put("extra", Tag::List(vec![(*display.description).clone()]));
        Widget {
            id,
            x: (x * 28.0).floor() as i32,
            y: (y * 27.0).floor() as i32,
            requirements,
            parent: None,
            children: Vec::new(),
            progress: None,
            description: Arc::new(Tag::Compound(c)),
            display,
        }
    }

    /// Drawn and hovered only if not hidden, or done.
    fn shown(&self) -> bool {
        !self.display.hidden || self.progress.is_some_and(|p| p.done)
    }

    fn percent(&self) -> f32 {
        self.progress.map_or(0.0, |p| p.percent)
    }

    /// `isMouseOver`: within its frame, edges included.
    fn is_mouse_over(&self, xo: i32, yo: i32, mx: i32, my: i32) -> bool {
        if !self.shown() {
            return false;
        }
        let (x0, y0) = (xo + self.x, yo + self.y);
        mx >= x0 && mx <= x0 + 26 && my >= y0 && my <= y0 + 26
    }
}

/// `AdvancementTab`.
#[derive(Debug, Clone)]
struct Tab {
    root: Arc<str>,
    kind: AdvancementTabType,
    /// Within its type.
    index: usize,
    icon: Stack,
    title: Arc<Tag>,
    background: Arc<str>,
    /// In the order they were added (a linked map); the root first.
    widgets: Vec<Widget>,
    by_id: HashMap<Arc<str>, usize>,
    scroll: [f64; 2],
    min: [i32; 2],
    max: [i32; 2],
    fade: f32,
    centered: bool,
    hovered: Option<usize>,
}

/// The tree's nodes by id, for the screen's walks up it.
struct Nodes<'a> {
    view: &'a AdvancementsView,
    by_id: HashMap<&'a str, usize>,
}

impl<'a> Nodes<'a> {
    fn new(view: &'a AdvancementsView) -> Nodes<'a> {
        let by_id = view
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (&*n.id, i))
            .collect();
        Nodes { view, by_id }
    }

    fn get(&self, id: &str) -> Option<&'a ruthenium_sim::advancements::Node> {
        self.by_id.get(id).map(|&i| &self.view.nodes[i])
    }

    /// `AdvancementNode.root`.
    fn root(&self, mut id: &'a str) -> &'a str {
        for _ in 0..self.view.nodes.len() {
            match self
                .get(id)
                .and_then(|n| n.parent.as_deref())
                .and_then(|p| self.get(p))
            {
                Some(p) => id = &p.id,
                None => break,
            }
        }
        id
    }

    /// `findFirstVisibleParent`: the nearest ancestor with a display.
    fn first_visible_parent(&self, id: &str) -> Option<&'a str> {
        let mut node = self.get(id)?;
        for _ in 0..self.view.nodes.len() {
            node = self.get(node.parent.as_deref()?)?;
            if node.display.is_some() {
                return Some(&node.id);
            }
        }
        None
    }
}

impl Tab {
    /// `AdvancementTab.create`: a root with a display and a background makes one.
    fn create(index: usize, root: &ruthenium_sim::advancements::Node) -> Option<Tab> {
        let display = root.display.as_ref()?;
        let background = display.background.clone()?;
        let (kind, index) = AdvancementTabType::of(index)?;
        let mut tab = Tab {
            root: root.id.clone(),
            kind,
            index,
            icon: display.icon.clone(),
            title: display.title.clone(),
            background,
            widgets: Vec::new(),
            by_id: HashMap::new(),
            scroll: [0.0; 2],
            min: [i32::MAX; 2],
            max: [i32::MIN; 2],
            fade: 0.0,
            centered: false,
            hovered: None,
        };
        tab.widgets.push(Widget::new(
            root.id.clone(),
            display.clone(),
            root.x,
            root.y,
            root.requirements.len(),
        ));
        tab.by_id.insert(root.id.clone(), 0);
        tab.bounds(0);
        Some(tab)
    }

    /// `copyPosition`.
    fn copy_position(&mut self, from: &Tab) {
        self.scroll = from.scroll;
        self.min = from.min;
        self.max = from.max;
        self.centered = from.centered;
    }

    fn bounds(&mut self, i: usize) {
        let w = &self.widgets[i];
        self.min = [self.min[0].min(w.x), self.min[1].min(w.y)];
        self.max = [self.max[0].max(w.x + 28), self.max[1].max(w.y + 27)];
    }

    /// `addAdvancement` / `addWidget`: in, then every widget looks for its parent.
    fn add(&mut self, node: &ruthenium_sim::advancements::Node, nodes: &Nodes<'_>) {
        let Some(display) = node.display.clone() else {
            return;
        };
        let w = Widget::new(
            node.id.clone(),
            display,
            node.x,
            node.y,
            node.requirements.len(),
        );
        let i = match self.by_id.get(&node.id) {
            Some(&i) => {
                self.widgets[i] = w;
                i
            }
            None => {
                self.widgets.push(w);
                self.by_id.insert(node.id.clone(), self.widgets.len() - 1);
                self.widgets.len() - 1
            }
        };
        self.bounds(i);
        for j in 0..self.widgets.len() {
            if self.widgets[j].parent.is_some() {
                continue;
            }
            let Some(parent) = nodes.first_visible_parent(&self.widgets[j].id) else {
                continue;
            };
            if let Some(&p) = self.by_id.get(parent) {
                self.widgets[j].parent = Some(p);
                self.widgets[p].children.push(j);
            }
        }
    }

    fn scroll_whole(&self) -> [i32; 2] {
        self.scroll.map(|s| s.floor() as i32)
    }

    /// `canScrollHorizontally`, `canScrollVertically`.
    fn can_scroll(&self) -> [bool; 2] {
        [
            self.max[0] - self.min[0] > ADVANCEMENT_INSIDE[2],
            self.max[1] - self.min[1] > ADVANCEMENT_INSIDE[3],
        ]
    }

    /// `scroll`.
    fn scroll(&mut self, x: f64, y: f64) {
        let [h, v] = self.can_scroll();
        // `Mth.clamp(double)`: below the least is the least, whatever the most.
        let clamp = |v: f64, min: f64, max: f64| if v < min { min } else { v.min(max) };
        if h {
            self.scroll[0] = clamp(
                self.scroll[0] + x,
                -f64::from(self.max[0] - ADVANCEMENT_INSIDE[2]),
                0.0,
            );
        }
        if v {
            self.scroll[1] = clamp(
                self.scroll[1] + y,
                -f64::from(self.max[1] - ADVANCEMENT_INSIDE[3]),
                0.0,
            );
        }
    }

    /// `tick`: the hovered advancement, and the shade fading towards it.
    fn tick(&mut self, mx: i32, my: i32) {
        let mut hovering = false;
        if mx > 0 && mx < ADVANCEMENT_INSIDE[2] && my > 0 && my < ADVANCEMENT_INSIDE[3] {
            let [sx, sy] = self.scroll_whole();
            if let Some(i) = self
                .widgets
                .iter()
                .position(|w| w.is_mouse_over(sx, sy, mx, my))
            {
                hovering = true;
                self.hovered = Some(i);
            }
        }
        if hovering {
            self.fade = (self.fade + 0.06).clamp(0.0, 0.3);
        } else {
            self.fade = (self.fade - 0.12).clamp(0.0, 1.0);
            self.hovered = None;
        }
    }

    /// `extractContents`'s centring, the first time the tab is drawn.
    fn centre(&mut self) {
        if !self.centered {
            self.scroll[0] = f64::from(117 - (self.max[0] + self.min[0]) / 2);
            self.scroll[1] = f64::from(56 - (self.max[1] + self.min[1]) / 2);
            self.centered = true;
        }
    }
}

/// What the screen is drawn with.
#[allow(missing_debug_implementations)]
pub struct AdvancementDrawContext<'a> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
    /// The in-world menu background's texture.
    pub background: Option<u32>,
    /// Menu Background Blur's radius.
    pub blur: u32,
    pub textures: &'a AdvancementTextures,
    pub nick: Option<&'a NickSwap>,
    /// Milliseconds on the menu's clock: the screen ticks every 50.
    pub millis: i64,
}

/// A place the screen lays out, for tests and the owner: in GUI units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvancementPlaces {
    /// The window's corner.
    pub window: [i32; 2],
    /// Each tab's corner, its type and whether it is selected.
    pub tabs: Vec<([i32; 2], AdvancementTabType, bool)>,
    /// The selected tab's advancements' frames (x, y) and whether each shows.
    pub widgets: Vec<([i32; 2], bool)>,
    /// The Done button.
    pub done: [i32; 4],
}

/// The screen.
#[derive(Debug)]
pub struct AdvancementsScreen {
    size: [i32; 2],
    pointer: (f64, f64),
    /// The tabs in the order of their roots (a linked map).
    tabs: Vec<Tab>,
    selected: Option<usize>,
    /// `isScrolling`.
    scrolling: bool,
    /// The button held (`MouseHandler.activeButton`), for drags.
    held: Option<u8>,
    generation: u64,
    resets: u64,
    next_tick: Option<i64>,
    memory: HudMemory,
}

fn translated(key: &str, with: Vec<Tag>) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    if !with.is_empty() {
        c.put("with", Tag::List(with));
    }
    Arc::new(Tag::Compound(c))
}

static TITLE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("gui.advancements", Vec::new()));
static EMPTY: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("advancements.empty", Vec::new()));
static SAD: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("advancements.sad_label", Vec::new()));
static DONE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("gui.done", Vec::new()));

/// `advancements.progress` of two numbers.
pub(super) fn progress_tag(a: i32, b: i32) -> Arc<Tag> {
    translated(
        "advancements.progress",
        vec![Tag::String(a.to_string()), Tag::String(b.to_string())],
    )
}

/// A picture's whole texture as a sprite of `w` x `h` that stretches.
const fn whole(w: u32, h: u32) -> SpriteInfo {
    SpriteInfo {
        uv: [0.0, 0.0, 1.0, 1.0],
        width: w,
        height: h,
        scaling: GuiScaling::Stretch,
    }
}

impl AdvancementsScreen {
    /// `init`: the listener set (`onAdvancementsUpdated` and `onSelectedTabChanged`),
    /// then the tab told to the server, the first if none.
    pub fn open(
        client: &mut AdvancementTabChoice,
        view: &Arc<AdvancementsView>,
        out: &mut Vec<AdvancementOutcome>,
    ) -> AdvancementsScreen {
        let mut s = AdvancementsScreen {
            size: [0, 0],
            pointer: (0.0, 0.0),
            tabs: Vec::new(),
            selected: None,
            scrolling: false,
            held: None,
            generation: view.generation,
            resets: view.resets,
            next_tick: None,
            memory: HudMemory::default(),
        };
        s.updated(client, view, out);
        let selected = client.selected.clone();
        s.selected_changed(selected.as_deref());
        let tab = match s.selected {
            None if !s.tabs.is_empty() => Some(s.tabs[0].root.clone()),
            i => i.map(|i| s.tabs[i].root.clone()),
        };
        client.set(tab, true, Some(&mut s), out);
        s
    }

    /// The tree as the game thread published it: `onAdvancementsCleared` after a reset,
    /// `onAdvancementsUpdated` after any update.
    pub fn sync(
        &mut self,
        client: &mut AdvancementTabChoice,
        view: &Arc<AdvancementsView>,
        out: &mut Vec<AdvancementOutcome>,
    ) {
        if view.resets != self.resets {
            self.resets = view.resets;
            self.tabs.clear();
            self.selected = None;
        }
        if view.generation != self.generation {
            self.generation = view.generation;
            self.updated(client, view, out);
        }
    }

    /// `onAdvancementsUpdated`: the tabs made again, each where it was scrolled.
    fn updated(
        &mut self,
        client: &mut AdvancementTabChoice,
        view: &AdvancementsView,
        out: &mut Vec<AdvancementOutcome>,
    ) {
        let selected_root = self.selected.map(|i| self.tabs[i].root.clone());
        let old = std::mem::take(&mut self.tabs);
        let nodes = Nodes::new(view);
        for root in view.nodes.iter().filter(|n| n.parent.is_none()) {
            if self.tabs.iter().any(|t| t.root == root.id) {
                continue;
            }
            if let Some(mut tab) = Tab::create(self.tabs.len(), root) {
                if let Some(o) = old.iter().find(|t| t.root == root.id) {
                    tab.copy_position(o);
                }
                self.tabs.push(tab);
            }
        }
        for task in view.nodes.iter().filter(|n| n.parent.is_some()) {
            let root = nodes.root(&task.id);
            if let Some(tab) = self.tabs.iter_mut().find(|t| &*t.root == root) {
                tab.add(task, &nodes);
            }
        }
        for (id, p) in &view.progress {
            if nodes.get(id).is_none() {
                continue;
            }
            let root = nodes.root(id);
            if let Some(tab) = self.tabs.iter_mut().find(|t| &*t.root == root)
                && let Some(&i) = tab.by_id.get(id)
            {
                tab.widgets[i].progress = Some(*p);
            }
        }
        self.selected = selected_root.and_then(|r| self.tabs.iter().position(|t| t.root == r));
        if self.selected.is_none() && !self.tabs.is_empty() {
            self.selected = Some(0);
            let root = self.tabs[0].root.clone();
            client.set(Some(root), true, Some(self), out);
        }
    }

    /// `onSelectedTabChanged`: the tab of that root, if there is one.
    pub fn selected_changed(&mut self, tab: Option<&str>) {
        self.selected = tab.and_then(|t| self.tabs.iter().position(|x| &*x.root == t));
    }

    /// The selected tab's root, if any.
    pub fn selected_root(&self) -> Option<&Arc<str>> {
        self.selected.map(|i| &self.tabs[i].root)
    }

    /// Lays the screen out for a screen `size` large (`repositionElements`).
    pub fn layout(&mut self, size: [i32; 2]) {
        self.size = size;
    }

    fn window(&self) -> [i32; 2] {
        let [w, h] = self.size;
        [
            (w - ADVANCEMENT_WINDOW[0]) / 2,
            (h - ADVANCEMENT_WINDOW[1]) / 2,
        ]
    }

    /// The Done button (`HeaderAndFooterLayout`'s footer, 33 tall).
    fn done(&self) -> [i32; 4] {
        let [w, h] = self.size;
        [(w - 200) / 2, h - 33 + (33 - 20) / 2, 200, 20]
    }

    /// Takes in where the pointer is.
    pub fn pointer(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
    }

    /// Where things are, as laid out now.
    pub fn places(&self) -> AdvancementPlaces {
        let [left, top] = self.window();
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let [x, y] = t.kind.at(t.index);
                ([left + x, top + y], t.kind, Some(i) == self.selected)
            })
            .collect();
        let widgets = self.selected.map_or_else(Vec::new, |i| {
            let t = &self.tabs[i];
            let [sx, sy] = t.scroll_whole();
            let (ox, oy) = (
                left + ADVANCEMENT_INSIDE[0] + sx,
                top + ADVANCEMENT_INSIDE[1] + sy,
            );
            t.widgets
                .iter()
                .map(|w| ([ox + w.x + 3, oy + w.y], w.shown()))
                .collect()
        });
        AdvancementPlaces {
            window: [left, top],
            tabs,
            widgets,
            done: self.done(),
        }
    }

    /// The selected tab's scroll, for tests.
    pub fn scroll(&self) -> Option<[f64; 2]> {
        self.selected.map(|i| self.tabs[i].scroll)
    }

    /// The hovered advancement's id and the shade, for tests.
    pub fn hovered(&self) -> Option<(Arc<str>, f32)> {
        let t = &self.tabs[self.selected?];
        Some((t.widgets[t.hovered?].id.clone(), t.fade))
    }

    /// An input event (`mouseClicked`, `mouseDragged`, `mouseReleased`,
    /// `mouseScrolled`); keys are the owner's (Escape and the advancements key close).
    pub fn event(
        &mut self,
        client: &mut AdvancementTabChoice,
        event: UiEvent,
        out: &mut Vec<AdvancementOutcome>,
    ) {
        match event {
            UiEvent::Press { x, y, button, .. } => {
                self.pointer = (x, y);
                self.held = Some(button);
                if button == LEFT {
                    let [xo, yo] = self.window();
                    if let Some(t) = self
                        .tabs
                        .iter()
                        .find(|t| t.kind.is_mouse_over(xo, yo, t.index, x, y))
                    {
                        let root = t.root.clone();
                        client.set(Some(root), true, Some(self), out);
                    }
                    // `super.mouseClicked`: the Done button.
                    let [bx, by, bw, bh] = self.done();
                    if x >= f64::from(bx)
                        && y >= f64::from(by)
                        && x < f64::from(bx + bw)
                        && y < f64::from(by + bh)
                    {
                        out.push(AdvancementOutcome::Click);
                        out.push(AdvancementOutcome::Close);
                    }
                }
            }
            UiEvent::Moved { x, y } => {
                let (dx, dy) = (x - self.pointer.0, y - self.pointer.1);
                self.pointer = (x, y);
                // `mouseDragged`, while a button is held.
                match self.held {
                    Some(LEFT) => {
                        if !self.scrolling {
                            self.scrolling = true;
                        } else if let Some(i) = self.selected {
                            self.tabs[i].scroll(dx, dy);
                        }
                    }
                    Some(_) => self.scrolling = false,
                    None => {}
                }
            }
            UiEvent::Release { .. } => {
                self.held = None;
                self.scrolling = false;
            }
            UiEvent::Scroll { amount, .. } => {
                if let Some(i) = self.selected {
                    self.tabs[i].scroll(0.0, amount * SCROLL_SPEED);
                }
            }
            UiEvent::Key(_) | UiEvent::Char(_) => {}
        }
    }

    /// `tick` (each client tick): the selected tab's hover under the pointer.
    pub fn tick(&mut self) {
        let [left, top] = self.window();
        let (mx, my) = (self.pointer.0 as i32, self.pointer.1 as i32);
        if let Some(i) = self.selected {
            self.tabs[i].tick(
                mx - left - ADVANCEMENT_INSIDE[0],
                my - top - ADVANCEMENT_INSIDE[1],
            );
        }
    }

    /// The ticks due by `millis`, a tick each 50 ms from the first frame (at most a
    /// second's worth at once).
    fn ticks(&mut self, millis: i64) {
        let next = *self.next_tick.get_or_insert(millis + 50);
        if millis - next > 1000 {
            self.next_tick = Some(millis + 50);
            self.tick();
            return;
        }
        while let Some(n) = self.next_tick.filter(|n| millis >= *n) {
            self.tick();
            self.next_tick = Some(n + 50);
        }
    }

    /// Lays out the screen into `layers` for this frame (`extractRenderState`).
    pub fn draw(&mut self, layers: &mut DialogLayers, cx: &AdvancementDrawContext<'_>) {
        self.ticks(cx.millis);
        self.memory.nick_set(cx.nick);
        self.memory.begin();
        layers.begin();
        layers.size = self.size;
        layers.shown = true;
        // Not in-game UI: what is under it blurs, the menu background over it.
        layers.blur = cx.blur;
        let [w, h] = self.size;
        let [left, top] = self.window();
        let (mx, my) = self.pointer;
        let font = cx.font;
        let lang = cx.lang;
        let texture = cx.sprites.texture;
        let sprites = &cx.sprites.advancement;

        // `super.extractRenderState`: the background, the title, Done.
        let layout = layers.layer(None);
        if let Some(t) = cx.background {
            let tile = SpriteInfo {
                scaling: GuiScaling::Tile {
                    width: 32,
                    height: 32,
                },
                ..whole(32, 32)
            };
            layout.under.blit(&tile, t, 0, 0, w, h, WHITE);
        }
        let title = self.memory.lines(&TITLE, Wrap::Single, font, lang)[0].clone();
        layout.styled(&title, [0, 0], 1, (w - title.width) / 2, 12, WHITE, true);
        let done = self.done();
        let lit = contains(done, mx, my);
        layout.book_button(
            cx.sprites,
            font,
            lang,
            &mut self.memory,
            done,
            &DONE,
            true,
            lit,
        );

        // `extractInside`.
        let inside = [
            left + ADVANCEMENT_INSIDE[0],
            top + ADVANCEMENT_INSIDE[1],
            left + ADVANCEMENT_INSIDE[0] + ADVANCEMENT_INSIDE[2],
            top + ADVANCEMENT_INSIDE[1] + ADVANCEMENT_INSIDE[3],
        ];
        match self.selected {
            None => {
                let layout = layers.layer(None);
                layout
                    .under
                    .fill(inside[0], inside[1], inside[2], inside[3], 0xFF00_0000);
                let mid = inside[0] + 117;
                let empty = self.memory.lines(&EMPTY, Wrap::Single, font, lang)[0].clone();
                layout.styled(
                    &empty,
                    [0, 0],
                    1,
                    mid - empty.width / 2,
                    inside[1] + 56 - 4,
                    WHITE,
                    true,
                );
                let sad = self.memory.lines(&SAD, Wrap::Single, font, lang)[0].clone();
                layout.styled(
                    &sad,
                    [0, 0],
                    1,
                    mid - sad.width / 2,
                    inside[3] - 9,
                    WHITE,
                    true,
                );
            }
            Some(i) => {
                let tab = &mut self.tabs[i];
                tab.centre();
                layers.layer(Some(inside));
                let (layout, stacks) = layers.current_and_stacks();
                draw_contents(layout, stacks, sprites, texture, cx.textures, tab, inside);
            }
        }

        // `extractWindow`.
        let (layout, stacks) = {
            layers.layer(None);
            layers.current_and_stacks()
        };
        if let Some(t) = cx.textures.window {
            layout.under.blit_part(
                &whole(256, 256),
                t,
                [256, 256],
                [0, 0],
                left,
                top,
                ADVANCEMENT_WINDOW[0],
                ADVANCEMENT_WINDOW[1],
                WHITE,
            );
        }
        if self.tabs.len() > 1 {
            for (i, t) in self.tabs.iter().enumerate() {
                let [x, y] = t.kind.at(t.index);
                let [tw, th] = t.kind.size();
                let sprite = &sprites.tabs[t.kind as usize][usize::from(Some(i) == self.selected)]
                    [t.kind.sprite(t.index)];
                layout
                    .under
                    .blit(sprite, texture, left + x, top + y, tw, th, WHITE);
            }
            for t in &self.tabs {
                let [x, y] = t.kind.icon_at(t.index);
                push_item(layout, stacks, &t.icon, left + x, top + y);
            }
        }
        let window_title = self
            .selected
            .map_or_else(|| TITLE.clone(), |i| self.tabs[i].title.clone());
        let window_title = self.memory.lines(&window_title, Wrap::Single, font, lang)[0].clone();
        layout.styled(
            &window_title,
            [0, 0],
            1,
            left + TITLE_AT[0],
            top + TITLE_AT[1],
            WINDOW_TITLE_COLOUR,
            false,
        );

        // `extractTooltips`: the shade and the hovered advancement's box, from the
        // inside's corner.
        if let Some(i) = self.selected {
            let (layout, stacks) = {
                layers.layer(None);
                layers.current_and_stacks()
            };
            let tab = &self.tabs[i];
            let alpha = (tab.fade * 255.0).floor() as u32;
            if alpha > 0 {
                layout
                    .under
                    .fill(inside[0], inside[1], inside[2], inside[3], alpha << 24);
            }
            if let Some(hovered) = tab.hovered {
                let hover = Hover {
                    font,
                    lang,
                    sprites,
                    texture,
                    screen: [left, top],
                    origin: [inside[0], inside[1]],
                    screen_width: w,
                };
                hover.draw(layout, stacks, &mut self.memory, tab, hovered);
            }
        }
        if self.tabs.len() > 1 {
            let [xo, yo] = [left, top];
            if let Some(t) = self
                .tabs
                .iter()
                .rev()
                .find(|t| t.kind.is_mouse_over(xo, yo, t.index, mx, my))
            {
                let line = self.memory.lines(&t.title, Wrap::Single, font, lang)[0].clone();
                let layout = layers.layer(None);
                layout.tooltip_text(
                    cx.sprites,
                    &[line],
                    false,
                    None,
                    (mx as i32, my as i32),
                    (w, h),
                );
            }
        }
    }
}

fn contains([x, y, w, h]: [i32; 4], mx: f64, my: f64) -> bool {
    mx >= f64::from(x) && my >= f64::from(y) && mx < f64::from(x + w) && my < f64::from(y + h)
}

/// `fakeItem`: the stack's model at `(x, y)`, nothing else.
fn push_item(layout: &mut HudLayout, stacks: &mut Vec<Stack>, stack: &Stack, x: i32, y: i32) {
    if stack.is_empty() {
        return;
    }
    let slot = stacks.len();
    stacks.push(stack.clone());
    layout.items.push(HudItem {
        slot,
        x,
        y,
        squeeze: None,
        z: 0.0,
        owner: HudItemOwner::Nobody,
    });
}

/// `horizontalLine`.
fn h_line(list: &mut DrawList, x0: i32, x1: i32, y: i32, colour: u32) {
    let (a, b) = (x0.min(x1), x0.max(x1));
    list.fill(a, y, b + 1, y + 1, colour);
}

/// `verticalLine`.
fn v_line(list: &mut DrawList, x: i32, y0: i32, y1: i32, colour: u32) {
    let (a, b) = (y0.min(y1), y0.max(y1));
    list.fill(x, a + 1, x + 1, b, colour);
}

/// `AdvancementTab.extractContents`: the tiles, the lines (black under white), the
/// frames and the icons, all from the inside's corner plus the scroll. An icon wholly
/// outside is left out; the layer's scissor cuts one partly inside.
fn draw_contents(
    layout: &mut HudLayout,
    stacks: &mut Vec<Stack>,
    sprites: &AdvancementSprites,
    texture: u32,
    textures: &AdvancementTextures,
    tab: &Tab,
    inside: [i32; 4],
) {
    let [sx, sy] = tab.scroll_whole();
    let (ox, oy) = (inside[0], inside[1]);
    match textures.background(&tab.background) {
        Some(t) => {
            let (l, tp) = (sx % 16, sy % 16);
            for x in -1..=15 {
                for y in -1..=8 {
                    layout.under.blit(
                        &whole(16, 16),
                        t,
                        ox + l + 16 * x,
                        oy + tp + 16 * y,
                        16,
                        16,
                        WHITE,
                    );
                }
            }
        }
        // (A pack's own background isn't loaded: black instead of vanilla's missing
        // texture.)
        None => layout
            .under
            .fill(inside[0], inside[1], inside[2], inside[3], 0xFF00_0000),
    }
    let (xo, yo) = (ox + sx, oy + sy);
    for background in [true, false] {
        connectivity(&mut layout.under, tab, 0, xo, yo, background);
    }
    widgets(layout, stacks, sprites, texture, tab, 0, xo, yo, inside);
}

/// `extractConnectivity`, from widget `i` down.
fn connectivity(list: &mut DrawList, tab: &Tab, i: usize, xo: i32, yo: i32, background: bool) {
    let w = &tab.widgets[i];
    if let Some(p) = w.parent {
        let p = &tab.widgets[p];
        let dep_x = xo + p.x + 13;
        let split_x = xo + p.x + 26 + 4;
        let dep_y = yo + p.y + 13;
        let my_x = xo + w.x + 13;
        let my_y = yo + w.y + 13;
        if background {
            let c = 0xFF00_0000;
            h_line(list, split_x, dep_x, dep_y - 1, c);
            h_line(list, split_x + 1, dep_x, dep_y, c);
            h_line(list, split_x, dep_x, dep_y + 1, c);
            h_line(list, my_x, split_x - 1, my_y - 1, c);
            h_line(list, my_x, split_x - 1, my_y, c);
            h_line(list, my_x, split_x - 1, my_y + 1, c);
            v_line(list, split_x - 1, my_y, dep_y, c);
            v_line(list, split_x + 1, my_y, dep_y, c);
        } else {
            h_line(list, split_x, dep_x, dep_y, WHITE);
            h_line(list, my_x, split_x, my_y, WHITE);
            v_line(list, split_x, my_y, dep_y, WHITE);
        }
    }
    for &c in &w.children {
        connectivity(list, tab, c, xo, yo, background);
    }
}

/// `AdvancementWidget.extractRenderState`, from widget `i` down.
#[allow(clippy::too_many_arguments)]
fn widgets(
    layout: &mut HudLayout,
    stacks: &mut Vec<Stack>,
    sprites: &AdvancementSprites,
    texture: u32,
    tab: &Tab,
    i: usize,
    xo: i32,
    yo: i32,
    inside: [i32; 4],
) {
    let w = &tab.widgets[i];
    if w.shown() {
        let obtained = w.percent() >= 1.0;
        let frame = &sprites.frames[w.display.frame as usize][usize::from(!obtained)];
        layout
            .under
            .blit(frame, texture, xo + w.x + 3, yo + w.y, 26, 26, WHITE);
        let (ix, iy) = (xo + w.x + 8, yo + w.y + 5);
        if item_shows([ix, iy], inside) {
            push_item(layout, stacks, &w.display.icon, ix, iy);
        }
    }
    for &c in &w.children {
        widgets(layout, stacks, sprites, texture, tab, c, xo, yo, inside);
    }
}

/// What `extractHover` needs besides the widget.
struct Hover<'a> {
    font: &'a Font,
    lang: &'a dyn Lang,
    sprites: &'a AdvancementSprites,
    texture: u32,
    /// The window's corner (`screenxo`, `screenyo`).
    screen: [i32; 2],
    /// The inside's corner: what the tooltip is drawn from.
    origin: [i32; 2],
    screen_width: i32,
}

/// An advancement's box laid out: its lines and its width.
#[derive(Debug, Clone)]
pub struct AdvancementBox {
    pub title: Arc<[Arc<TextLine>]>,
    pub description: Arc<[Arc<TextLine>]>,
    pub width: i32,
}

/// `AdvancementWidget`'s constructor's text: the title split at 163, the description
/// split as near the widest line as it comes (`findOptimalLines`), the width of both.
pub fn advancement_box(
    memory: &mut HudMemory,
    font: &Font,
    lang: &dyn Lang,
    title: &Arc<Tag>,
    description: &Arc<Tag>,
    requirements: usize,
) -> AdvancementBox {
    let title_lines = memory.lines(title, Wrap::Split(163), font, lang);
    let title_width = title_lines
        .iter()
        .map(|l| l.width)
        .max()
        .unwrap_or(0)
        .max(80);
    let progress_width = if requirements > 1 {
        let n = requirements as i32;
        let tag = memory.progress_line(n, n);
        memory.lines(&tag, Wrap::Single, font, lang)[0].width + 8
    } else {
        0
    };
    let mut longest = 29 + title_width + progress_width;
    let mut best: Option<(f32, Arc<[Arc<TextLine>]>)> = None;
    for margin in SPLIT_OFFSETS {
        let lines = memory.lines(description, Wrap::Split(longest - margin), font, lang);
        let widest = lines.iter().map(|l| l.width).max().unwrap_or(0) as f32;
        let distance = (widest - longest as f32).abs();
        if distance <= 10.0 {
            best = Some((distance, lines));
            break;
        }
        if best.as_ref().is_none_or(|(d, _)| distance < *d) {
            best = Some((distance, lines));
        }
    }
    let description = best.map(|(_, l)| l).unwrap_or_default();
    for l in description.iter() {
        longest = longest.max(l.width);
    }
    AdvancementBox {
        title: title_lines,
        description,
        width: longest + 3 + 5,
    }
}

impl Hover<'_> {
    /// `AdvancementWidget.extractHover` (AdvancementWidget.java:196-293).
    fn draw(
        &self,
        layout: &mut HudLayout,
        stacks: &mut Vec<Stack>,
        memory: &mut HudMemory,
        tab: &Tab,
        i: usize,
    ) {
        let w = &tab.widgets[i];
        let [xo, yo] = tab.scroll_whole();
        let [ox, oy] = self.origin;
        let b = advancement_box(
            memory,
            self.font,
            self.lang,
            &w.display.title,
            &w.description,
            w.requirements,
        );
        let width = b.width;
        let title_bar = 9 * b.title.len() as i32 + 9 + 8;
        let title_top = yo + w.y + (26 - title_bar) / 2;
        let title_bottom = title_top + title_bar;
        let description_text = b.description.len() as i32 * 9;
        let description_height = 6 + description_text;
        let left_side = self.screen[0] + xo + w.x + width + 26 >= self.screen_width;
        let progress = w.progress.and_then(|p| p.text).map(|(a, b)| {
            let tag = memory.progress_line(a, b);
            memory.lines(&tag, Wrap::Single, self.font, self.lang)[0].clone()
        });
        let progress_width = progress.as_ref().map_or(0, |p| p.width);
        let top_side = title_bottom + description_height >= ADVANCEMENT_INSIDE[3];
        let amount = w.percent();
        let mut first_width = (amount * width as f32).floor() as i32;
        // Obtained or not: the box's halves, and the frame.
        let (first, second, frame) = if amount >= 1.0 {
            first_width = width / 2;
            (0, 0, 0)
        } else if first_width < 2 {
            first_width = width / 2;
            (1, 1, 1)
        } else if first_width > width - 2 {
            first_width = width / 2;
            (0, 0, 1)
        } else {
            (0, 1, 1)
        };
        let second_width = width - first_width;
        let title_left = if left_side {
            xo + w.x - width + 26 + 6
        } else {
            xo + w.x
        };
        let background_height = title_bar + description_height;
        let t = self.texture;
        if !b.description.is_empty() {
            let y = if top_side {
                title_bottom - background_height
            } else {
                title_top
            };
            layout.under.blit(
                &self.sprites.title_box,
                t,
                ox + title_left,
                oy + y,
                width,
                background_height,
                WHITE,
            );
        }
        let (bx, by) = (ox + title_left, oy + title_top);
        if first != second {
            // `blitSprite` of a part of a nine-slice sprite: the sprite 200 wide, clipped.
            let part = |layout: &mut HudLayout, sprite: &SpriteInfo, tx: i32, x: i32, pw: i32| {
                let mut whole = DrawList::default();
                whole.blit(sprite, t, x - tx, by, 200, title_bar, WHITE);
                for q in whole.quads() {
                    if let Some(q) = clip_quad(q, [x, by, x + pw, by + title_bar]) {
                        layout.under.extend(&[q]);
                    }
                }
            };
            part(layout, &self.sprites.boxes[first], 0, bx, first_width);
            part(
                layout,
                &self.sprites.boxes[second],
                200 - second_width,
                bx + first_width,
                second_width,
            );
        } else {
            layout.under.blit(
                &self.sprites.boxes[first],
                t,
                bx,
                by,
                width,
                title_bar,
                WHITE,
            );
        }
        let frame_sprite = &self.sprites.frames[w.display.frame as usize][frame];
        layout.under.blit(
            frame_sprite,
            t,
            ox + xo + w.x + 3,
            oy + yo + w.y,
            26,
            26,
            WHITE,
        );
        let description_left = title_left + 5;
        let (title_x, progress_x) = if left_side {
            (description_left, xo + w.x - progress_width)
        } else {
            (xo + w.x + 32, xo + w.x + width - progress_width - 5)
        };
        for (n, line) in b.title.iter().enumerate() {
            layout.styled(
                line,
                [0, 0],
                1,
                ox + title_x,
                oy + title_top + 9 + n as i32 * 9,
                WHITE,
                true,
            );
        }
        if let Some(p) = &progress {
            layout.styled(
                p,
                [0, 0],
                1,
                ox + progress_x,
                oy + title_top + 9,
                WHITE,
                true,
            );
        }
        let description_top = if top_side {
            title_top - description_text + 1
        } else {
            title_bottom
        };
        for (n, line) in b.description.iter().enumerate() {
            layout.styled(
                line,
                [0, 0],
                1,
                ox + description_left,
                oy + description_top + n as i32 * 9,
                DESCRIPTION_COLOUR,
                true,
            );
        }
        push_item(
            layout,
            stacks,
            &w.display.icon,
            ox + xo + w.x + 8,
            oy + yo + w.y + 5,
        );
    }
}

/// `AdvancementType` as an index into the frames.
const _: () = {
    assert!(AdvancementType::Task as usize == 0);
    assert!(AdvancementType::Challenge as usize == 1);
    assert!(AdvancementType::Goal as usize == 2);
};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ruthenium_assets::font::Glyph;
    use ruthenium_sim::advancements::Node;

    use super::*;

    /// `AdvancementTabGolden.java`: each tab type's corner and size by index, and
    /// `isMouseOver` at its edges (the window at (100, 50); x at the left edge, half in,
    /// half short of the right, the right edge, each against the same of y).
    const TAB_GOLDEN: &str = "\
ABOVE 0 0 -28 28 32 0000011001100000
ABOVE 7 224 -28 28 32 0000011001100000
BELOW 0 0 136 28 32 0000011001100000
BELOW 5 160 136 28 32 0000011001100000
LEFT 0 -28 0 32 28 0000011001100000
LEFT 4 -28 112 32 28 0000011001100000
RIGHT 0 248 0 32 28 0000011001100000
RIGHT 3 248 84 32 28 0000011001100000";

    #[test]
    fn tab_places_match_vanillas_tab_types() {
        for line in TAB_GOLDEN.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let kind = match f[0] {
                "ABOVE" => AdvancementTabType::Above,
                "BELOW" => AdvancementTabType::Below,
                "LEFT" => AdvancementTabType::Left,
                _ => AdvancementTabType::Right,
            };
            let n = |i: usize| f[i].parse::<i32>().unwrap();
            let index = n(1) as usize;
            assert_eq!(kind.at(index), [n(2), n(3)], "{line}");
            assert_eq!(kind.size(), [n(4), n(5)], "{line}");
            let [x, y] = kind.at(index).map(f64::from);
            let [w, h] = kind.size().map(f64::from);
            let xs = [100.0 + x, 100.5 + x, 100.0 + x + w - 0.5, 100.0 + x + w];
            let ys = [50.0 + y, 50.5 + y, 50.0 + y + h - 0.5, 50.0 + y + h];
            let over: String = xs
                .iter()
                .flat_map(|mx| ys.iter().map(move |my| (*mx, *my)))
                .map(|(mx, my)| {
                    if kind.is_mouse_over(100, 50, index, mx, my) {
                        '1'
                    } else {
                        '0'
                    }
                })
                .collect();
            assert_eq!(over, f[6], "{line}");
        }
        // `AdvancementTab.create`: 8 above, 8 below, 5 left, 5 right, then none.
        assert_eq!(
            AdvancementTabType::of(0),
            Some((AdvancementTabType::Above, 0))
        );
        assert_eq!(
            AdvancementTabType::of(8),
            Some((AdvancementTabType::Below, 0))
        );
        assert_eq!(
            AdvancementTabType::of(16),
            Some((AdvancementTabType::Left, 0))
        );
        assert_eq!(
            AdvancementTabType::of(25),
            Some((AdvancementTabType::Right, 4))
        );
        assert_eq!(AdvancementTabType::of(26), None);
        assert_eq!(
            (0..8)
                .map(|i| AdvancementTabType::Above.sprite(i))
                .collect::<Vec<_>>(),
            [0, 1, 1, 1, 1, 1, 1, 2]
        );
    }

    /// The made-up font of `AdvancementWidgetGolden.java`.
    fn font() -> Font {
        let advance = |c: char| match c {
            'a'..='j' => {
                let k = c as u32 - 'a' as u32;
                if k == 9 { 0.0 } else { 2.0 + (k % 7) as f32 }
            }
            '.' => 5.0,
            ' ' => 4.0,
            '0'..='9' => 5.0 + ((c as u32 - '0' as u32) % 3) as f32,
            _ => 6.0,
        };
        Font::of_glyphs(
            ('a'..='j')
                .chain(['.', ' ', '/'])
                .chain('0'..='9')
                .map(|c| {
                    (
                        c,
                        Glyph {
                            advance: advance(c),
                            ..Glyph::MISSING
                        },
                    )
                }),
        )
    }

    fn lang() -> HashMap<String, String> {
        HashMap::from([("advancements.progress".to_owned(), "%s/%s".to_owned())])
    }

    /// `AdvancementWidgetGolden.java 120`: the width, the title's lines and the
    /// description's lines of 120 boxes of made-up text.
    const WIDGET_GOLDEN: &str = "141 1 4 168 1 1 171 1 1 200 2 1 145 1 3 157 1 2 148 1 5 141 1 2 173 1 1 153 1 4 233 2 2 193 1 1 141 1 1 197 2 3 141 1 2 177 1 2 159 2 1 166 1 1 145 1 1 160 1 1 222 2 2 230 1 2 153 1 4 217 2 1 165 1 4 161 1 1 247 1 2 227 2 3 226 2 2 235 2 2 183 1 2 149 1 2 222 2 1 143 1 1 214 1 1 168 1 1 160 1 2 152 2 4 146 1 3 224 2 3 148 1 3 215 1 3 145 1 1 228 1 3 158 1 2 192 1 4 145 1 4 158 1 5 159 2 1 201 2 4 141 1 4 141 1 4 117 0 6 175 1 2 226 1 1 143 1 2 196 2 4 152 1 4 141 1 3 118 1 5 152 1 1 214 2 2 228 1 3 209 1 3 153 1 3 141 1 3 224 2 1 201 1 1 145 1 6 205 2 2 213 2 4 159 1 2 205 2 1 208 1 1 147 1 1 145 1 2 169 1 1 181 1 2 141 0 3 145 1 2 211 2 1 196 1 3 157 1 1 214 1 1 145 1 5 230 2 4 192 1 2 196 1 4 153 1 4 194 1 3 155 1 5 143 1 2 164 1 3 229 1 1 148 1 6 143 1 1 164 1 3 141 1 1 219 2 1 202 2 4 213 1 5 141 1 1 141 1 5 226 1 1 203 1 3 145 1 4 200 2 4 143 1 6 205 2 2 216 2 1 143 1 5 197 1 4 224 1 2 219 1 1 174 1 1 119 1 5 153 1 3 145 1 5 212 2 2 185 2 1";

    /// `AdvancementWidgetGolden.java 120 sparse`: the same of 120 boxes of long words
    /// (one space in 30), whose lines fall short of the width so that
    /// `findOptimalLines` tries its other split widths.
    const WIDGET_GOLDEN_SPARSE: &str = "195 1 3 211 2 3 168 1 5 204 2 2 237 1 1 141 1 1 145 1 1 157 1 3 239 2 1 143 1 3 211 1 2 181 1 4 143 1 2 168 1 2 141 1 4 159 3 3 183 1 1 155 1 5 164 1 1 178 2 1 223 2 2 193 2 1 161 2 3 227 2 2 236 2 1 186 2 1 145 1 7 220 3 1 201 2 1 153 1 3 202 1 1 197 1 2 199 2 1 191 2 1 148 1 3 224 2 2 219 2 4 237 2 1 200 2 1 226 2 1 193 1 5 157 1 5 145 1 5 165 1 4 143 1 7 171 2 5 168 1 6 222 1 4 145 1 6 159 1 2 141 1 3 196 1 1 144 1 2 160 1 3 161 1 5 164 2 4 187 1 1 141 1 7 170 1 1 201 2 0 214 1 3 214 2 1 195 1 4 186 2 1 145 1 3 153 1 2 206 1 5 141 0 6 117 1 0 226 2 1 145 1 5 144 1 7 211 1 2 150 1 3 143 1 4 222 3 1 157 2 2 238 2 2 145 1 4 226 2 1 153 1 5 159 2 5 153 1 4 117 1 4 230 2 2 143 1 5 140 2 6 166 1 6 185 1 3 223 1 1 117 1 9 190 1 4 218 2 3 141 1 1 220 1 3 173 1 5 204 1 1 145 1 6 157 1 2 141 1 3 188 1 2 209 2 2 164 1 2 170 1 4 236 2 3 187 1 4 181 2 4 208 2 1 143 1 4 143 1 2 235 1 1 141 1 6 174 1 4 184 2 5 223 2 5 209 1 1 190 2 4 228 3 4 157 1 3 178 2 4";

    struct Lcg(u64, bool);

    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }

        fn text(&mut self, max: u64) -> String {
            let len = self.next(max);
            (0..len)
                .map(|_| {
                    if self.1 {
                        let c = self.next(30) as usize;
                        return if c < 29 {
                            "abcdefghij.".as_bytes()[c % 11] as char
                        } else {
                            ' '
                        };
                    }
                    let c = self.next(13) as usize;
                    if c < 11 {
                        "abcdefghij.".as_bytes()[c] as char
                    } else {
                        ' '
                    }
                })
                .collect()
        }
    }

    fn display(
        title: &str,
        description: &str,
        frame: AdvancementType,
        background: bool,
        hidden: bool,
    ) -> Arc<Display> {
        Arc::new(Display {
            title: Arc::new(Tag::String(title.into())),
            description: Arc::new(Tag::String(description.into())),
            icon: Stack::empty(),
            frame,
            background: background.then(|| "minecraft:gui/advancements/backgrounds/stone".into()),
            show_toast: true,
            hidden,
        })
    }

    #[test]
    fn boxes_are_as_wide_as_vanillas() {
        boxes_match(Lcg(20261209, false), WIDGET_GOLDEN);
        boxes_match(Lcg(20261210, true), WIDGET_GOLDEN_SPARSE);
    }

    fn boxes_match(mut lcg: Lcg, golden: &str) {
        let (font, lang) = (font(), lang());
        let mut memory = HudMemory::default();
        let golden: Vec<i32> = golden.split(' ').map(|n| n.parse().unwrap()).collect();
        for (n, want) in golden.chunks(3).enumerate() {
            let (title, description) = (lcg.text(60), lcg.text(160));
            let frame = [
                AdvancementType::Task,
                AdvancementType::Challenge,
                AdvancementType::Goal,
            ][lcg.next(3) as usize];
            let requirements = 1 + lcg.next(12) as usize;
            let w = Widget::new(
                "m:a".into(),
                display(&title, &description, frame, false, false),
                0.0,
                0.0,
                requirements,
            );
            memory.begin();
            let b = advancement_box(
                &mut memory,
                &font,
                &lang,
                &w.display.title,
                &w.description,
                requirements,
            );
            assert_eq!(
                [b.width, b.title.len() as i32, b.description.len() as i32],
                want,
                "case {n}: {title:?} / {description:?}, {requirements} requirements"
            );
        }
    }

    fn node(id: &str, parent: Option<&str>, d: Option<Arc<Display>>, x: f32, y: f32) -> Node {
        Node {
            id: id.into(),
            parent: parent.map(Into::into),
            display: d,
            requirements: Arc::from(vec![vec!["c".to_owned()]]),
            x,
            y,
            ..Node::default()
        }
    }

    /// Two tabs (a root without a background makes none), a hidden one, and one that
    /// hangs under an advancement without a display (drawn under the nearest with one).
    fn view(generation: u64) -> Arc<AdvancementsView> {
        let d = |t: &str, bg| Some(display(t, "d", AdvancementType::Task, bg, false));
        let nodes = vec![
            node("m:story", None, d("story", true), 0.0, 0.0),
            node("m:nobg", None, d("nobg", false), 0.0, 0.0),
            node("m:nether", None, d("nether", true), 0.0, 0.0),
            node("m:mine", Some("m:story"), d("mine", false), 1.0, 0.0),
            node(
                "m:secret",
                Some("m:story"),
                Some(display("s", "d", AdvancementType::Goal, false, true)),
                1.0,
                1.0,
            ),
            node("m:plain", Some("m:mine"), None, 0.0, 0.0),
            node("m:deep", Some("m:plain"), d("deep", false), 12.0, 5.5),
        ];
        let progress = HashMap::from([(
            Arc::from("m:mine"),
            ProgressView {
                percent: 1.0,
                done: true,
                text: None,
            },
        )]);
        Arc::new(AdvancementsView {
            generation,
            resets: 0,
            nodes,
            progress,
        })
    }

    fn opened(m: &mut AdvancementTabChoice) -> (AdvancementsScreen, Vec<AdvancementOutcome>) {
        let mut out = Vec::new();
        let mut s = AdvancementsScreen::open(m, &view(1), &mut out);
        s.layout([480, 270]);
        (s, out)
    }

    fn seen(tab: &str) -> AdvancementOutcome {
        AdvancementOutcome::Seen(SeenAdvancements::OpenedTab(tab.into()))
    }

    /// `init`: `setListener` picks the first tab and tells the server, then `init`
    /// tells it again; the tabs and the advancements are where vanilla puts them.
    #[test]
    fn opening_shows_the_first_tab_and_tells_the_server_twice() {
        let mut choice = AdvancementTabChoice::default();
        let (s, out) = opened(&mut choice);
        assert_eq!(out, [seen("m:story"), seen("m:story")]);
        assert_eq!(choice.selected().map(|s| &**s), Some("m:story"));
        let p = s.places();
        assert_eq!(p.window, [114, 65]);
        assert_eq!(
            p.tabs,
            [
                ([114, 37], AdvancementTabType::Above, true),
                ([146, 37], AdvancementTabType::Above, false)
            ]
        );
        // From the inside's corner (123, 83), before the first draw centres it: the
        // frames 3 in; the hidden one doesn't show; the one under a display-less
        // advancement is a widget all the same.
        assert_eq!(
            p.widgets,
            [
                ([126, 83], true),
                ([154, 83], true),
                ([154, 110], false),
                ([462, 231], true)
            ]
        );
        assert_eq!(p.done, [140, 243, 200, 20]);
        // Opened again: the first tab again, whichever was selected.
        let mut out = Vec::new();
        choice.set(Some("m:nether".into()), false, None, &mut out);
        let (s, out) = opened(&mut choice);
        assert_eq!(out, [seen("m:story"), seen("m:story")]);
        assert_eq!(s.selected_root().map(|s| &**s), Some("m:story"));
        // No tabs: nothing to tell.
        let mut out = Vec::new();
        let empty = Arc::new(AdvancementsView::default());
        let s = AdvancementsScreen::open(&mut AdvancementTabChoice::default(), &empty, &mut out);
        assert_eq!((out, s.selected_root()), (Vec::new(), None));
    }

    fn press(x: f64, y: f64, button: u8) -> UiEvent {
        UiEvent::Press {
            x,
            y,
            button,
            shift: false,
        }
    }

    /// `mouseClicked`: a tab with the left button selects it and tells the server; Done
    /// clicks and closes. The server's tab (`setSelectedTab(tab, false)`) shows without
    /// a word back; one that isn't a tab leaves the screen empty until the next update
    /// picks the first again.
    #[test]
    fn tabs_switch_by_click_and_by_the_server() {
        let mut choice = AdvancementTabChoice::default();
        let (mut s, _) = opened(&mut choice);
        let mut out = Vec::new();
        s.event(&mut choice, press(160.0, 50.0, 3), &mut out);
        assert_eq!(out, []);
        s.event(&mut choice, press(160.0, 50.0, LEFT), &mut out);
        assert_eq!(out, [seen("m:nether")]);
        assert_eq!(s.selected_root().map(|s| &**s), Some("m:nether"));
        out.clear();
        s.event(&mut choice, press(146.0, 50.0, LEFT), &mut out);
        assert_eq!(out, [], "the tab's edge is not in it");
        s.event(&mut choice, press(240.0, 260.0, LEFT), &mut out);
        assert_eq!(out, [AdvancementOutcome::Click, AdvancementOutcome::Close]);
        out.clear();
        choice.set(Some("m:story".into()), false, Some(&mut s), &mut out);
        assert_eq!(
            (out.as_slice(), s.selected_root().map(|s| &**s)),
            (&[][..], Some("m:story"))
        );
        choice.set(Some("m:mine".into()), false, Some(&mut s), &mut out);
        assert_eq!(s.selected_root(), None);
        s.sync(&mut choice, &view(2), &mut out);
        assert_eq!(out, [seen("m:story")]);
        assert_eq!(s.selected_root().map(|s| &**s), Some("m:story"));
    }

    /// `mouseDragged`: the first drag only starts the scroll, the rest move it (within
    /// bounds); another button stops it; the wheel scrolls 16 a notch, where the tab is
    /// taller than the inside.
    #[test]
    fn dragging_and_the_wheel_scroll_the_tab() {
        let mut choice = AdvancementTabChoice::default();
        let (mut s, _) = opened(&mut choice);
        let mut out = Vec::new();
        let moved = |x, y| UiEvent::Moved { x, y };
        s.event(&mut choice, press(200.0, 120.0, LEFT), &mut out);
        s.event(&mut choice, moved(190.0, 110.0), &mut out);
        assert_eq!(s.scroll(), Some([0.0, 0.0]));
        s.event(&mut choice, moved(180.0, 100.0), &mut out);
        // From 0 to 364 across and 0 to 175 down (the last at 12 x 28, 5.5 x 27): both
        // ways are larger than the inside.
        assert_eq!(s.scroll(), Some([-10.0, -10.0]));
        s.event(&mut choice, moved(-500.0, -500.0), &mut out);
        assert_eq!(s.scroll(), Some([-(364.0 - 234.0), -(175.0 - 113.0)]));
        s.event(
            &mut choice,
            UiEvent::Release {
                x: 0.0,
                y: 0.0,
                button: LEFT,
            },
            &mut out,
        );
        s.event(&mut choice, press(0.0, 0.0, 3), &mut out);
        s.event(&mut choice, moved(100.0, 100.0), &mut out);
        assert_eq!(
            s.scroll(),
            Some([-130.0, -62.0]),
            "another button doesn't drag"
        );
        s.event(
            &mut choice,
            UiEvent::Release {
                x: 0.0,
                y: 0.0,
                button: 3,
            },
            &mut out,
        );
        s.event(
            &mut choice,
            UiEvent::Scroll {
                x: 0.0,
                y: 0.0,
                amount: 1.0,
            },
            &mut out,
        );
        assert_eq!(s.scroll(), Some([-130.0, -46.0]));
        assert_eq!(out, []);
    }

    /// `AdvancementTab.tick`: over a shown frame (edges in) the shade comes 0.06 a tick
    /// up to 0.3; off it, it goes 0.12 a tick and the hover goes at once. A hidden one
    /// isn't hovered.
    #[test]
    fn the_hover_shades_in_by_ticks() {
        let mut choice = AdvancementTabChoice::default();
        let (mut s, _) = opened(&mut choice);
        // "m:mine" (x 28, y 0) from the inside's corner (123, 83): 151 to 177 across.
        s.pointer(151.0 + 26.0, 83.0 + 26.0);
        s.tick();
        let (id, fade) = s.hovered().unwrap();
        assert_eq!((&*id, fade), ("m:mine", 0.06));
        for _ in 0..10 {
            s.tick();
        }
        assert_eq!(s.hovered().unwrap().1, 0.3);
        s.pointer(151.0 + 27.0, 83.0);
        s.tick();
        assert_eq!(s.hovered(), None);
        // The hidden one: nothing.
        s.pointer(151.0 + 2.0, 83.0 + 27.0 + 2.0);
        s.tick();
        assert_eq!(s.hovered(), None);
    }

    fn named_sprites(names: &std::cell::RefCell<Vec<String>>) -> HudSprites {
        HudSprites::with(99, |id| {
            let mut list = names.borrow_mut();
            list.push(id.path().to_owned());
            SpriteInfo {
                uv: [(list.len() - 1) as f32, 0.0, list.len() as f32, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        })
    }

    /// What a frame lays out: the window and its tiles from their textures, the tab
    /// sprites (the selected one's, the first and middle ones), the title in the window,
    /// the frames, and once a tick has found the pointer over one, its box.
    #[test]
    fn a_frame_draws_vanillas_parts_where_they_go() {
        let names = std::cell::RefCell::new(Vec::new());
        let sprites = named_sprites(&names);
        let (font, lang) = (font(), lang());
        let textures = AdvancementTextures {
            window: Some(5),
            backgrounds: vec![("advancements/backgrounds/stone".into(), 6)],
        };
        let mut choice = AdvancementTabChoice::default();
        let (mut s, _) = opened(&mut choice);
        s.pointer(160.0, 90.0);
        let mut layers = DialogLayers::default();
        let draw = |s: &mut AdvancementsScreen, layers: &mut DialogLayers, millis| {
            let cx = AdvancementDrawContext {
                sprites: &sprites,
                font: &font,
                lang: &lang,
                background: None,
                blur: 4,
                textures: &textures,
                nick: None,
                millis,
            };
            s.draw(layers, &cx);
        };
        draw(&mut s, &mut layers, 0);
        let names = names.borrow();
        let quads = |layers: &DialogLayers, name: &str| -> Vec<[i32; 4]> {
            layers
                .layers()
                .iter()
                .flat_map(|l| l.layout.under.quads())
                .filter(|q| {
                    q.texture == 99 && names.get(q.uv[0] as usize).map(String::as_str) == Some(name)
                })
                .map(|q| {
                    [
                        q.rect[0] as i32,
                        q.rect[1] as i32,
                        q.rect[2] as i32,
                        q.rect[3] as i32,
                    ]
                })
                .collect()
        };
        let textured = |layers: &DialogLayers, t: u32| {
            layers
                .layers()
                .iter()
                .flat_map(|l| l.layout.under.quads())
                .filter(|q| q.texture == t)
                .count()
        };
        assert_eq!(layers.blur, 4);
        assert_eq!(textured(&layers, 5), 1, "the window");
        assert_eq!(
            textured(&layers, 6),
            17 * 10,
            "the tiles, -1 to 15 by -1 to 8"
        );
        assert_eq!(
            quads(&layers, "advancements/tab_above_left_selected"),
            [[114, 37, 142, 69]]
        );
        assert_eq!(
            quads(&layers, "advancements/tab_above_middle"),
            [[146, 37, 174, 69]]
        );
        // Centred: (117 - (364 + 0) / 2, 56 - (175 + 0) / 2) = (-65, -31).
        assert_eq!(s.scroll(), Some([-65.0, -31.0]));
        assert_eq!(
            quads(&layers, "advancements/task_frame_unobtained"),
            [[61, 52, 87, 78], [397, 200, 423, 226]]
        );
        assert_eq!(
            quads(&layers, "advancements/task_frame_obtained"),
            [[89, 52, 115, 78]]
        );
        let window_title = drawn_texts(&layers)
            .into_iter()
            .find(|t| t.0 == "story")
            .unwrap();
        assert_eq!(
            window_title,
            ("story".into(), 122, 71, WINDOW_TITLE_COLOUR, false)
        );
        assert!(quads(&layers, "advancements/title_box").is_empty());
        // Dragged 60 right and down (to (-5, 0)), "m:mine" is inside at 146 to 172, 83 to
        // 109: a tick after the pointer is over it, its box.
        let mut out = Vec::new();
        s.event(&mut choice, press(200.0, 150.0, LEFT), &mut out);
        s.event(&mut choice, UiEvent::Moved { x: 200.0, y: 150.0 }, &mut out);
        s.event(&mut choice, UiEvent::Moved { x: 260.0, y: 210.0 }, &mut out);
        assert_eq!(s.scroll(), Some([-5.0, 0.0]));
        s.pointer(150.0, 90.0);
        draw(&mut s, &mut layers, 49);
        assert_eq!(s.hovered(), None, "not ticked yet");
        draw(&mut s, &mut layers, 60);
        assert_eq!(s.hovered().map(|h| h.0.to_string()), Some("m:mine".into()));
        // (The test's sprites stretch: one quad each.) On the right, below its title.
        let title_box = quads(&layers, "advancements/title_box");
        assert_eq!(
            (title_box.len(), title_box[0][0], title_box[0][1]),
            (1, 146, 83)
        );
        assert!(!quads(&layers, "advancements/box_obtained").is_empty());
        assert!(
            drawn_texts(&layers)
                .iter()
                .any(|t| t.0 == "mine" && t.1 == 146 + 32)
        );
    }

    fn drawn_texts(layers: &DialogLayers) -> Vec<(String, i32, i32, u32, bool)> {
        layers
            .layers()
            .iter()
            .flat_map(|l| l.layout.texts[..l.layout.texts_used].iter())
            .map(|t| {
                let s = match &t.line {
                    Some(l) => l.chars.iter().map(|(c, _)| *c).collect(),
                    None => t.text.clone(),
                };
                (s, t.x as i32, t.y as i32, t.color, t.shadow)
            })
            .collect()
    }
}
