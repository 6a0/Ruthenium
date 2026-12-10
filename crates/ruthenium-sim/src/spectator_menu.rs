//! The spectator menu (`SpectatorGui`, `SpectatorMenu`, `RootSpectatorMenuCategory`,
//! `TeleportToPlayerMenuCategory`, `TeleportToTeamMenuCategory`, `PlayerMenuItem`):
//! what a spectator's hotbar keys, Select On Hotbar (`keySpectatorHotbar`, the middle
//! button) and the wheel open and choose in place of the hotbar, and the teleports to
//! players it asks the server for (`ServerboundTeleportToEntityPacket`).
//!
//! The menu is made when a key opens it: the root's two categories take the players
//! the list shows that are not spectators, ordered by their ids (`PROFILE_ORDER`, Java's
//! signed `UUID.compareTo`), and the teams that have such a player, in the order the
//! scoreboard's `Object2ObjectOpenHashMap` keeps them ([`TeamOrder`]). A team's players
//! are made into a category of their own when it is chosen. Which of them are enabled
//! follows their game mode as the list has it now (`PlayerInfo` is live). The menu
//! fades out five to seven seconds after a key last chose in it, and closes once it has
//! faded while the HUD draws it ([`SpectatorGui::frame`]).

use std::cmp::Ordering;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use ruthenium_javamath::random::JavaRandom;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::packets::{Property, play};

use crate::avatar::SkinSource;
use crate::entity::{PlayerInfos, Team, Teams};

/// `SpectatorGui.FADE_OUT_DELAY` and `FADE_OUT_TIME`, in milliseconds.
const FADE_OUT_DELAY: i64 = 5000;
const FADE_OUT_TIME: f32 = 2000.0;
/// `SpectatorPage.NO_SELECTION`.
pub const NO_SELECTION: i32 = -1;

fn translatable(key: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.to_owned()));
    Arc::new(Tag::Compound(c))
}

/// The menu's own words (`spectatorMenu.*`), made once so the HUD lays each out once.
struct Words {
    close: Arc<Tag>,
    previous_page: Arc<Tag>,
    next_page: Arc<Tag>,
    root_prompt: Arc<Tag>,
    teleport: Arc<Tag>,
    teleport_prompt: Arc<Tag>,
    team_teleport: Arc<Tag>,
    team_teleport_prompt: Arc<Tag>,
    empty: Arc<Tag>,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| Words {
    close: translatable("spectatorMenu.close"),
    previous_page: translatable("spectatorMenu.previous_page"),
    next_page: translatable("spectatorMenu.next_page"),
    root_prompt: translatable("spectatorMenu.root.prompt"),
    teleport: translatable("spectatorMenu.teleport"),
    teleport_prompt: translatable("spectatorMenu.teleport.prompt"),
    team_teleport: translatable("spectatorMenu.team_teleport"),
    team_teleport_prompt: translatable("spectatorMenu.team_teleport.prompt"),
    empty: Arc::new(Tag::String(String::new())),
});

/// A player the menu can teleport to (`PlayerMenuItem`): what it reads of its
/// `PlayerInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorPlayer {
    pub id: u128,
    /// The item's name: the profile's (`Component.literal`).
    pub name: Arc<Tag>,
    /// As the list has it now, or had it last before the player left.
    pub game_mode: i32,
    pub textures: Option<Property>,
}

impl SpectatorPlayer {
    /// The player `id` as the list has it.
    pub fn of(id: u128, info: &crate::entity::PlayerInfo) -> SpectatorPlayer {
        SpectatorPlayer {
            id,
            name: Arc::new(Tag::String(info.name.clone())),
            game_mode: info.game_mode,
            textures: info.textures.clone(),
        }
    }

    /// `PlayerMenuItem.isEnabled`: not a spectator.
    pub fn enabled(&self) -> bool {
        self.game_mode != play::SPECTATOR
    }

    /// `PlayerInfo.getSkin`.
    fn skin(&self) -> Arc<SkinSource> {
        Arc::new(SkinSource::Player {
            id: self.id,
            textures: self.textures.clone(),
        })
    }
}

/// Java's `UUID.compareTo`: the high halves, then the low, each as a signed long.
pub fn spectator_uuid_order(a: u128, b: u128) -> Ordering {
    let halves = |id: u128| ((id >> 64) as u64 as i64, id as u64 as i64);
    halves(a).cmp(&halves(b))
}

/// `new TeleportToPlayerMenuCategory(players)`: those who are not spectators, by id.
fn teleport_category(players: &[SpectatorPlayer]) -> Vec<SpectatorPlayer> {
    let mut items: Vec<_> = players.iter().filter(|p| p.enabled()).cloned().collect();
    items.sort_by(|a, b| spectator_uuid_order(a.id, b.id));
    items
}

/// A team of the team category (`TeleportToTeamMenuCategory.TeamSelectionItem`): its
/// players that were not spectators as it was made, and the one whose face it shows,
/// picked at random.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorTeam {
    pub name: String,
    /// `PlayerTeam.getDisplayName`, and its colour (a `ChatFormatting` ordinal).
    pub display_name: Arc<Tag>,
    pub colour: Option<i32>,
    pub players: Vec<SpectatorPlayer>,
    pub icon: usize,
}

/// What a category holds (`SpectatorMenuCategory`).
#[derive(Debug, Clone, PartialEq)]
enum Category {
    Root,
    /// Players to teleport to: the root's, or a team's.
    Players(Vec<SpectatorPlayer>),
    Teams,
}

/// One of the nine slots' items (`SpectatorMenuItem`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpectatorItem<'a> {
    /// `SpectatorMenu.EMPTY_SLOT`.
    Empty,
    Close,
    ScrollLeft,
    ScrollRight {
        enabled: bool,
    },
    TeleportToPlayer {
        enabled: bool,
    },
    TeleportToTeam {
        enabled: bool,
    },
    Player(&'a SpectatorPlayer),
    Team(&'a SpectatorTeam),
}

impl SpectatorItem<'_> {
    /// `isEnabled`.
    pub fn enabled(&self) -> bool {
        match *self {
            SpectatorItem::Empty => false,
            SpectatorItem::Close | SpectatorItem::ScrollLeft | SpectatorItem::Team(_) => true,
            SpectatorItem::ScrollRight { enabled }
            | SpectatorItem::TeleportToPlayer { enabled }
            | SpectatorItem::TeleportToTeam { enabled } => enabled,
            SpectatorItem::Player(p) => p.enabled(),
        }
    }

    /// `getName`.
    pub fn name(&self) -> Arc<Tag> {
        let w = &*WORDS;
        match *self {
            SpectatorItem::Empty => w.empty.clone(),
            SpectatorItem::Close => w.close.clone(),
            SpectatorItem::ScrollLeft => w.previous_page.clone(),
            SpectatorItem::ScrollRight { .. } => w.next_page.clone(),
            SpectatorItem::TeleportToPlayer { .. } => w.teleport.clone(),
            SpectatorItem::TeleportToTeam { .. } => w.team_teleport.clone(),
            SpectatorItem::Player(p) => p.name.clone(),
            SpectatorItem::Team(t) => t.display_name.clone(),
        }
    }
}

/// What choosing an item asks of the menu's owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chosen {
    /// `exit`: the menu closes.
    Exit,
    /// `PlayerMenuItem.selectItem`: `ServerboundTeleportToEntityPacket` with this id.
    Teleport(u128),
}

/// `SpectatorMenu`: the category shown, its page and the selected slot.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorMenu {
    /// What the root's two categories were made of as the menu opened.
    players: Vec<SpectatorPlayer>,
    teams: Vec<SpectatorTeam>,
    category: Category,
    selected: i32,
    page: i32,
}

impl SpectatorMenu {
    /// `new SpectatorMenu`, with the root's categories made of `listed`, the players
    /// the list shows (`getListedOnlinePlayers`, [`spectator_listed`]), and `teams`
    /// ([`spectator_teams`]).
    pub fn new(listed: &[SpectatorPlayer], teams: Vec<SpectatorTeam>) -> SpectatorMenu {
        SpectatorMenu {
            players: teleport_category(listed),
            teams,
            category: Category::Root,
            selected: NO_SELECTION,
            page: 0,
        }
    }

    fn category_len(&self) -> i32 {
        match &self.category {
            Category::Root => 2,
            Category::Players(p) => p.len() as i32,
            Category::Teams => self.teams.len() as i32,
        }
    }

    fn category_item(&self, index: usize) -> SpectatorItem<'_> {
        match &self.category {
            Category::Root if index == 0 => SpectatorItem::TeleportToPlayer {
                enabled: !self.players.is_empty(),
            },
            Category::Root => SpectatorItem::TeleportToTeam {
                enabled: !self.teams.is_empty(),
            },
            Category::Players(p) => SpectatorItem::Player(&p[index]),
            Category::Teams => SpectatorItem::Team(&self.teams[index]),
        }
    }

    /// `getItem`: slot 0 goes back a page past the first, 7 goes on (enabled while the
    /// category has more), 8 closes; the rest show the category's items, seven on the
    /// first page and six on the others.
    pub fn item(&self, slot: i32) -> SpectatorItem<'_> {
        let index = slot + self.page * 6;
        if self.page > 0 && slot == 0 {
            SpectatorItem::ScrollLeft
        } else if slot == 7 {
            SpectatorItem::ScrollRight {
                enabled: index < self.category_len(),
            }
        } else if slot == 8 {
            SpectatorItem::Close
        } else if index >= 0 && index < self.category_len() {
            self.category_item(index as usize)
        } else {
            SpectatorItem::Empty
        }
    }

    /// `getSelectedItem`.
    pub fn selected_item(&self) -> SpectatorItem<'_> {
        self.item(self.selected)
    }

    pub fn selected_slot(&self) -> i32 {
        self.selected
    }

    pub fn page(&self) -> i32 {
        self.page
    }

    /// The category's `getPrompt`.
    pub fn prompt(&self) -> Arc<Tag> {
        let w = &*WORDS;
        match self.category {
            Category::Root => w.root_prompt.clone(),
            Category::Players(_) => w.teleport_prompt.clone(),
            Category::Teams => w.team_teleport_prompt.clone(),
        }
    }

    /// What the line above the slots says (`extractAction`): the selected item's
    /// name, or the category's prompt while nothing is selected.
    pub fn line(&self) -> Arc<Tag> {
        match self.selected_item() {
            SpectatorItem::Empty => self.prompt(),
            item => item.name(),
        }
    }

    /// `selectSlot`: an item chosen a second time is used if it is enabled; any other
    /// that is not empty is selected.
    fn select_slot(&mut self, slot: i32) -> Option<Chosen> {
        let item = self.item(slot);
        if item == SpectatorItem::Empty {
            return None;
        }
        if self.selected == slot && item.enabled() {
            return self.select_item(slot);
        }
        self.selected = slot;
        None
    }

    /// `SpectatorMenuItem.selectItem` of the (enabled) item in `slot`.
    fn select_item(&mut self, slot: i32) -> Option<Chosen> {
        let category = match self.item(slot) {
            SpectatorItem::Empty => return None,
            SpectatorItem::Close => return Some(Chosen::Exit),
            // (`menu.page += direction`: the selected slot stays where it was.)
            SpectatorItem::ScrollLeft => {
                self.page -= 1;
                return None;
            }
            SpectatorItem::ScrollRight { .. } => {
                self.page += 1;
                return None;
            }
            SpectatorItem::Player(p) => return p.enabled().then_some(Chosen::Teleport(p.id)),
            SpectatorItem::TeleportToPlayer { .. } => Category::Players(self.players.clone()),
            SpectatorItem::TeleportToTeam { .. } => Category::Teams,
            SpectatorItem::Team(t) => Category::Players(teleport_category(&t.players)),
        };
        // `selectCategory`.
        self.category = category;
        self.selected = NO_SELECTION;
        self.page = 0;
        None
    }

    /// Every player the menu holds, wherever it is.
    fn players_mut(&mut self) -> impl Iterator<Item = &mut SpectatorPlayer> {
        let category = match &mut self.category {
            Category::Players(p) => Some(p.iter_mut()),
            _ => None,
        };
        (self.players.iter_mut())
            .chain(self.teams.iter_mut().flat_map(|t| t.players.iter_mut()))
            .chain(category.into_iter().flatten())
    }
}

/// What a slot shows (`extractIcon`).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum SpectatorIcon {
    #[default]
    Empty,
    Close,
    ScrollLeft,
    ScrollRight,
    TeleportToPlayer,
    TeleportToTeam,
    /// A player's face (`PlayerFaceExtractor`).
    Player(Arc<SkinSource>),
    /// A team: its colour (`0xRRGGBB`) and a member's face.
    Team {
        skin: Arc<SkinSource>,
        colour: Option<u32>,
    },
}

/// One of the nine slots as the HUD draws it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpectatorSlot {
    pub icon: SpectatorIcon,
    pub enabled: bool,
}

/// The menu as a frame draws it (`SpectatorGui.extractHotbar`, `extractAction`).
#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorMenuRecord {
    /// When a key last chose in it (`lastSelectionTime`): it fades out from three
    /// seconds after until five ([`spectator_alpha`]).
    pub last_selection: Instant,
    /// `SpectatorPage.getSelectedSlot` (-1: none).
    pub selected: i32,
    pub slots: [SpectatorSlot; 9],
    /// The line above them: the selected item's name or the category's prompt.
    pub line: Arc<Tag>,
    /// `player.isSpectator()`: the line is drawn.
    pub line_shown: bool,
}

/// `SpectatorGui.getHotbarAlpha` at `now` for a menu chosen in at `last` (none: closed,
/// `lastSelectionTime` 0): 1 for three seconds, then down to 0 over two (the delay of
/// five less the time of two, SpectatorGui.java:39-42).
pub fn spectator_alpha(last: Option<Instant>, now: Instant) -> f32 {
    let Some(last) = last else {
        return 0.0;
    };
    let delta = match now.checked_duration_since(last) {
        Some(since) => {
            FADE_OUT_DELAY.saturating_sub(since.as_millis().min(i64::MAX as u128) as i64)
        }
        None => FADE_OUT_DELAY + last.duration_since(now).as_millis().min(1 << 40) as i64,
    };
    (delta as f32 / FADE_OUT_TIME).clamp(0.0, 1.0)
}

/// `SpectatorGui`: the menu while it is open, and when a key last chose in it.
#[derive(Debug, Clone)]
pub struct SpectatorGui {
    menu: Option<SpectatorMenu>,
    last_selection: Option<Instant>,
    /// What picks a team's face (`RandomSource.createThreadLocalInstance`).
    random: JavaRandom,
}

impl Default for SpectatorGui {
    fn default() -> SpectatorGui {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i64);
        SpectatorGui {
            menu: None,
            last_selection: None,
            random: JavaRandom::new(seed),
        }
    }
}

impl SpectatorGui {
    /// `isMenuActive`.
    pub fn is_menu_active(&self) -> bool {
        self.menu.is_some()
    }

    pub fn menu(&self) -> Option<&SpectatorMenu> {
        self.menu.as_ref()
    }

    /// `getHotbarAlpha`.
    pub fn alpha(&self, now: Instant) -> f32 {
        spectator_alpha(self.last_selection, now)
    }

    /// `onSpectatorMenuClosed`.
    pub fn close(&mut self) {
        self.menu = None;
        self.last_selection = None;
    }

    fn chosen(&mut self, chosen: Option<Chosen>) -> Option<u128> {
        match chosen? {
            Chosen::Exit => {
                self.close();
                None
            }
            Chosen::Teleport(id) => Some(id),
        }
    }

    /// `onHotbarSelected`: a hotbar key opens the menu, or selects (and then uses) its
    /// slot. Returns the player to teleport to, if one was chosen.
    pub fn on_hotbar_selected(
        &mut self,
        slot: i32,
        now: Instant,
        open: impl FnOnce(&mut JavaRandom) -> SpectatorMenu,
    ) -> Option<u128> {
        self.last_selection = Some(now);
        match &mut self.menu {
            Some(menu) => {
                let chosen = menu.select_slot(slot);
                self.chosen(chosen)
            }
            None => {
                self.menu = Some(open(&mut self.random));
                None
            }
        }
    }

    /// `onHotbarActionKeyPressed`: Select On Hotbar opens the menu, or uses its selected
    /// slot. Returns the player to teleport to, if one was chosen.
    pub fn on_hotbar_action_key_pressed(
        &mut self,
        now: Instant,
        open: impl FnOnce(&mut JavaRandom) -> SpectatorMenu,
    ) -> Option<u128> {
        self.last_selection = Some(now);
        match &mut self.menu {
            Some(menu) => {
                let selected = menu.selected;
                if selected == NO_SELECTION {
                    return None;
                }
                let chosen = menu.select_slot(selected);
                self.chosen(chosen)
            }
            None => {
                self.menu = Some(open(&mut self.random));
                None
            }
        }
    }

    /// `onMouseScrolled` (the wheel's notches, already negated as `MouseHandler` passes
    /// them): the selection moves past empty and disabled slots, and stays where it is
    /// when none is left that way. Only while the menu is open.
    pub fn on_mouse_scrolled(&mut self, wheel: i32, now: Instant) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let mut slot = menu.selected + wheel;
        while (0..=8).contains(&slot) && !menu.item(slot).enabled() {
            slot += wheel;
        }
        if (0..=8).contains(&slot) {
            menu.select_slot(slot);
            self.last_selection = Some(now);
        }
    }

    /// `extractHotbar`, while the HUD draws it: a menu that has faded out closes.
    pub fn frame(&mut self, now: Instant) {
        if self.menu.is_some() && self.alpha(now) <= 0.0 {
            self.close();
        }
    }

    /// Takes in the players' game modes as the list has them now (the menu's items read
    /// their `PlayerInfo`, which lives on): one who left keeps the last.
    /// (`game_mode`: a player's as the list has it, none for one no longer in it.)
    pub fn refresh(&mut self, game_mode: impl Fn(u128) -> Option<i32>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        for p in menu.players_mut() {
            if let Some(mode) = game_mode(p.id) {
                p.game_mode = mode;
            }
        }
    }

    /// The menu as the HUD draws it; `line_shown`: the player is a spectator by the
    /// player list (`isSpectator`).
    pub fn record(&self, line_shown: bool) -> Option<SpectatorMenuRecord> {
        let menu = self.menu.as_ref()?;
        let last_selection = self.last_selection?;
        let slots = std::array::from_fn(|slot| {
            let item = menu.item(slot as i32);
            let icon = match item {
                SpectatorItem::Empty => SpectatorIcon::Empty,
                SpectatorItem::Close => SpectatorIcon::Close,
                SpectatorItem::ScrollLeft => SpectatorIcon::ScrollLeft,
                SpectatorItem::ScrollRight { .. } => SpectatorIcon::ScrollRight,
                SpectatorItem::TeleportToPlayer { .. } => SpectatorIcon::TeleportToPlayer,
                SpectatorItem::TeleportToTeam { .. } => SpectatorIcon::TeleportToTeam,
                SpectatorItem::Player(p) => SpectatorIcon::Player(p.skin()),
                SpectatorItem::Team(t) => SpectatorIcon::Team {
                    skin: t.players[t.icon].skin(),
                    colour: t
                        .colour
                        .and_then(|c| usize::try_from(c).ok())
                        .and_then(|c| ruthenium_protocol::text::NAMED_COLORS.get(c))
                        .map(|(_, rgb)| *rgb),
                },
            };
            SpectatorSlot {
                icon,
                enabled: item.enabled(),
            }
        });
        Some(SpectatorMenuRecord {
            last_selection,
            selected: menu.selected,
            slots,
            line: menu.line(),
            line_shown,
        })
    }
}

/// The players the list shows (`getListedOnlinePlayers`), for a new menu.
pub fn spectator_listed(players: &PlayerInfos) -> Vec<SpectatorPlayer> {
    players
        .iter()
        .filter(|(_, p)| p.listed)
        .map(|(id, p)| SpectatorPlayer::of(id, p))
        .collect()
}

/// `TeleportToTeamMenuCategory.createTeamEntries`: in the scoreboard's order, each team
/// with its members the list has (`getPlayerInfo` by name, listed or not) that are not
/// spectators, one of them picked at random for its face; a team without any is left
/// out.
pub fn spectator_teams(
    teams: &Teams,
    players: &PlayerInfos,
    random: &mut JavaRandom,
) -> Vec<SpectatorTeam> {
    teams
        .spectator_ordered()
        .filter_map(|team: &Team| {
            let members: Vec<SpectatorPlayer> = teams
                .spectator_members(&team.name)
                .filter_map(|name| {
                    let (id, info) = players.iter().find(|(_, p)| p.name == name)?;
                    (info.game_mode != play::SPECTATOR).then(|| SpectatorPlayer::of(id, info))
                })
                .collect();
            if members.is_empty() {
                return None;
            }
            let icon = random.next_int(members.len() as i32) as usize;
            Some(SpectatorTeam {
                name: team.name.clone(),
                display_name: Arc::new(team.display_name.clone()),
                colour: team.colour,
                players: members,
                icon,
            })
        })
        .collect()
}

/// The order fastutil's `Object2ObjectOpenHashMap<String, _>` (the scoreboard's
/// `teamsByName`, default size 16, load factor 0.75) keeps its keys in, as they are put
/// in and taken out: a key's place is `HashCommon.mix(hashCode) & mask`, probing
/// upwards; a removal shifts the keys after it back (`shiftKeys`); the table doubles
/// past three quarters full and halves again below a sixteenth (never under its first
/// size), moving the keys from the top down (`rehash`); it is iterated from the top
/// down (`MapIterator`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamOrder {
    table: Vec<Option<String>>,
    size: usize,
}

/// `HashCommon.arraySize(16, 0.75f)`: the table's first and smallest size.
const MIN_N: usize = 32;

impl Default for TeamOrder {
    fn default() -> TeamOrder {
        TeamOrder {
            table: vec![None; MIN_N],
            size: 0,
        }
    }
}

/// `String.hashCode`: over the UTF-16 units.
fn java_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// `HashCommon.mix(int)`.
fn mix(x: i32) -> usize {
    let h = (x as u32).wrapping_mul(0x9E37_79B9);
    (h ^ (h >> 16)) as usize
}

/// `HashCommon.maxFill(n, 0.75f)`.
fn max_fill(n: usize) -> usize {
    ((n as f32 * 0.75).ceil() as usize).min(n - 1)
}

/// `HashCommon.arraySize(expected, 0.75f)`.
fn array_size(expected: usize) -> usize {
    ((expected as f32 / 0.75).ceil() as usize)
        .next_power_of_two()
        .max(2)
}

impl TeamOrder {
    fn mask(&self) -> usize {
        self.table.len() - 1
    }

    fn find(&self, key: &str) -> Option<usize> {
        let mask = self.mask();
        let mut pos = mix(java_hash(key)) & mask;
        loop {
            match &self.table[pos] {
                None => return None,
                Some(k) if k == key => return Some(pos),
                Some(_) => pos = (pos + 1) & mask,
            }
        }
    }

    /// `put` of a key (one it holds keeps its place).
    pub fn put(&mut self, key: &str) {
        if self.find(key).is_some() {
            return;
        }
        let mask = self.mask();
        let mut pos = mix(java_hash(key)) & mask;
        while self.table[pos].is_some() {
            pos = (pos + 1) & mask;
        }
        self.table[pos] = Some(key.to_owned());
        // (`if (size++ >= maxFill) rehash(arraySize(size + 1, f))`.)
        let old = self.size;
        self.size += 1;
        if old >= max_fill(self.table.len()) {
            self.rehash(array_size(self.size + 1));
        }
    }

    /// `remove` (`removeEntry`, `shiftKeys`).
    pub fn remove(&mut self, key: &str) {
        let Some(mut pos) = self.find(key) else {
            return;
        };
        self.size -= 1;
        let mask = self.mask();
        loop {
            let last = pos;
            pos = (last + 1) & mask;
            let moved = loop {
                let Some(current) = &self.table[pos] else {
                    break None;
                };
                let slot = mix(java_hash(current)) & mask;
                let stays = if last <= pos {
                    last >= slot || slot > pos
                } else {
                    last >= slot && slot > pos
                };
                if stays {
                    break Some(pos);
                }
                pos = (pos + 1) & mask;
            };
            match moved {
                Some(from) => self.table[last] = self.table[from].take(),
                None => {
                    self.table[last] = None;
                    break;
                }
            }
        }
        let n = self.table.len();
        if n > MIN_N && self.size < max_fill(n) / 4 && n > 16 {
            self.rehash(n / 2);
        }
    }

    fn rehash(&mut self, new_n: usize) {
        let mask = new_n - 1;
        let mut table = vec![None; new_n];
        for key in self.table.iter_mut().rev().filter_map(Option::take) {
            let mut pos = mix(java_hash(&key)) & mask;
            while table[pos].is_some() {
                pos = (pos + 1) & mask;
            }
            table[pos] = Some(key);
        }
        self.table = table;
    }

    /// The keys as the map iterates them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.table.iter().rev().flatten().map(String::as_str)
    }
}

#[cfg(test)]
mod tests;
