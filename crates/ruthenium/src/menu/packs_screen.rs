//! The Resource Packs' client side (`PackSelectionScreen` and its
//! `PackSelectionModel`), shown in the Options window's Resources section: the model of
//! the packs listed and chosen, the lists shown of it (filtered by the search), the packs'
//! icons, the watch on the packs folder (the lists are made again a second after it
//! changes, as vanilla's 20 ticks), files dropped on the window, and vanilla's questions on
//! the way (`ConfirmScreen`, `AlertScreen`, the symlink warning). Leaving the section,
//! Done or Escape commits the model (vanilla's screen closing); the settings keep the
//! choice, and the resources are made again if it changed (`Options.updateResourcePacks`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ruthenium_gpu::{Arrival, TextureDesc, TextureId};
use ruthenium_protocol::text::{Lang, StyledText};
use ruthenium_render::Renderer;
use ruthenium_ui::hud::toast::SystemToastId;
use ruthenium_ui::modern::{
    Action, FormScreen, FormSpec, Key, Moves, PackRowView, PacksEvent, PacksKey, PacksScreen, Rect,
    SettingsEvent, Side, UiScale,
};

use super::{
    Clipboard, Menu, SCANCODE_BACKSPACE, SCANCODE_DELETE, SCANCODE_DOWN, SCANCODE_END,
    SCANCODE_ESCAPE, SCANCODE_HOME, SCANCODE_KP_ENTER, SCANCODE_LEFT, SCANCODE_RETURN,
    SCANCODE_RIGHT, SCANCODE_SPACE, SCANCODE_TAB, SCANCODE_UP, SCANCODE_V, Screen, SettingsOf,
    button,
};
use crate::local_packs::{self, Detected, Model, PackInfo, Watch};

/// How often the packs folder is looked at, and how long after a change the lists are
/// made again (`RELOAD_COOLDOWN`, 20 ticks).
const WATCH_EVERY: Duration = Duration::from_millis(500);
const RELOAD_AFTER: Duration = Duration::from_secs(1);
/// Icons read and uploaded in a frame, at most.
const ICONS_A_FRAME: usize = 3;
/// vanilla's link for the symlink warning (`CommonLinks.SYMLINK_HELP`).
const SYMLINK_HELP: &str = "https://aka.ms/MinecraftSymLinks";

/// An icon's levels, and its texture while a row in view (or nearly) shows it.
#[derive(Debug)]
struct Picture {
    levels: Vec<Vec<u8>>,
    texture: Option<TextureId>,
}

impl Picture {
    fn new(rgba: Vec<u8>) -> Picture {
        Picture {
            levels: super::server_icon::mip_levels(rgba, local_packs::ICON_SIZE),
            texture: None,
        }
    }
}

/// What a pack's row shows as its icon.
#[derive(Debug)]
enum Icon {
    Own(Picture),
    /// It has none: vanilla's for such packs, one for all of them.
    Unknown,
}

/// What a question on the way is about.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Question {
    /// Taking an incompatible pack into use (`pack.incompatible.confirm.title`).
    Incompatible(String),
    /// Copying dropped files into the packs folder (`pack.dropConfirm`).
    Drop(Vec<PathBuf>),
    /// A notice with only a way back (the rejected entries, the symlink warning).
    Notice,
}

/// See the module docs.
#[derive(Debug)]
pub(super) struct PacksView {
    pub(super) ui: PacksScreen,
    model: Model,
    /// The ids each list shows (after the search), in its order.
    shown: [Vec<String>; 2],
    /// What the folder held when last looked at, and when to look again.
    watch: Option<(Watch, Instant)>,
    reload_at: Option<Instant>,
    icons: HashMap<String, Icon>,
    /// The lists are to be handed to the screen again; the pack to keep selected.
    stale: bool,
    keep: Option<String>,
    pub(super) question: Option<(Question, Box<FormScreen>)>,
    /// vanilla's icon for a pack without one, once read.
    unknown_icon: Option<Option<Picture>>,
}

/// Vanilla's English for the components the packs screen's lists show, for while the
/// game's own language isn't read yet.
const ENGLISH: [(&str, &str); 11] = [
    ("resourcePack.vanilla.name", "Default"),
    (
        "resourcePack.vanilla.description",
        "The default look and feel of Minecraft",
    ),
    ("resourcePack.programmer_art.name", "Programmer Art"),
    ("resourcePack.high_contrast.name", "High Contrast"),
    ("resourcePack.server.name", "World Specific Resources"),
    ("pack.nameAndSource", "%s (%s)"),
    ("pack.source.builtin", "built-in"),
    ("pack.source.server", "server"),
    (
        "pack.incompatible.new",
        "(Made for a newer version of Minecraft)",
    ),
    (
        "pack.incompatible.old",
        "(Made for an older version of Minecraft)",
    ),
    ("pack.incompatible.unknown", "(Broken or incompatible)"),
];

/// What a row of a pack says: its title, its description (`getExtendedDescription`,
/// gray where it says nothing of its colour), and an incompatible one's warning.
fn row_texts(
    p: &PackInfo,
    lang: &dyn Lang,
) -> (StyledText, StyledText, Option<(StyledText, StyledText)>) {
    let title = StyledText::from_json_in(&p.title, lang);
    let description = StyledText::from_json_in(&p.extended_description(), lang);
    let warning = (!p.compatibility.is_compatible()).then(|| {
        let style = ruthenium_protocol::text::Style::default();
        (
            StyledText::literal("Incompatible", style),
            StyledText::literal(p.compatibility.description(), style),
        )
    });
    (title, description, warning)
}

/// Whether a pack matches the search (`filterEntries`: its id, title or description
/// holds the words, case aside).
fn matches_search(p: &PackInfo, words: &str, lang: &dyn Lang) -> bool {
    if words.trim().is_empty() {
        return true;
    }
    let words = words.to_lowercase();
    p.id.to_lowercase().contains(&words)
        || StyledText::from_json_in(&p.title, lang)
            .plain()
            .to_lowercase()
            .contains(&words)
        || StyledText::from_json_in(&p.description, lang)
            .plain()
            .to_lowercase()
            .contains(&words)
}

impl PacksView {
    fn new(ui: PacksScreen, model: Model, folder: Option<&std::path::Path>) -> PacksView {
        PacksView {
            ui,
            model,
            shown: [Vec::new(), Vec::new()],
            watch: folder.map(|f| (Watch::look(f), Instant::now() + WATCH_EVERY)),
            reload_at: None,
            icons: HashMap::new(),
            stale: true,
            keep: None,
            question: None,
            unknown_icon: None,
        }
    }

    /// Hands the lists to the screen again (the search applied, the icons as they are).
    fn refresh(
        &mut self,
        fonts: &ruthenium_ui::text::Fonts,
        lang: &dyn Lang,
        ready: impl Fn(TextureId) -> Option<u32>,
    ) {
        let words = self.ui.search().to_owned();
        let keep = self.keep.take();
        for side in [Side::Available, Side::Selected] {
            let packs = match side {
                Side::Available => self.model.unselected(),
                Side::Selected => self.model.selected(),
            };
            let packs: Vec<&PackInfo> = packs
                .iter()
                .filter(|p| matches_search(p, &words, lang))
                .collect();
            let texts: Vec<_> = packs.iter().map(|p| row_texts(p, lang)).collect();
            let views: Vec<PackRowView> = packs
                .iter()
                .zip(&texts)
                .map(|(p, (title, description, warning))| PackRowView {
                    title,
                    description,
                    hover: warning.as_ref().map(|(t, d)| (t, d)),
                    icon: self.icon_texture(&p.id).and_then(&ready),
                    incompatible: !p.compatibility.is_compatible(),
                    moves: Moves {
                        overlay: self.model.shows_overlay(&p.id),
                        select: self.model.can_select(&p.id),
                        unselect: self.model.can_unselect(&p.id),
                        up: self.model.can_move_up(&p.id),
                        down: self.model.can_move_down(&p.id),
                    },
                })
                .collect();
            let at = keep
                .as_ref()
                .and_then(|k| packs.iter().position(|p| &p.id == k));
            self.ui.set_rows(fonts, side, &views, at);
            self.shown[side as usize] = packs.iter().map(|p| p.id.clone()).collect();
        }
        self.stale = false;
    }

    /// The texture of a pack's icon, if it is on the GPU.
    fn icon_texture(&self, id: &str) -> Option<TextureId> {
        match self.icons.get(id)? {
            Icon::Own(p) => p.texture,
            Icon::Unknown => self.unknown_icon.as_ref()?.as_ref()?.texture,
        }
    }

    /// The packs whose rows are in view or nearly.
    fn near(&self) -> Vec<String> {
        [Side::Available, Side::Selected]
            .into_iter()
            .flat_map(|side| {
                let rows = self.shown[side as usize].iter().enumerate();
                rows.filter(move |(i, _)| self.ui.row_near(side, *i))
            })
            .map(|(_, id)| id.clone())
            .collect()
    }

    /// The icons a row of `near` shows that are not on the GPU yet, and the textures no
    /// such row needs any more. (A folder of hundreds of packs has only its rows in view
    /// there: the textures' table is the world's too.)
    fn icons_follow(&mut self, near: &[String]) -> (Vec<&mut Picture>, Vec<TextureId>) {
        let (mut wanted, mut over) = (Vec::new(), Vec::new());
        let mut unknown_shows = false;
        for (id, icon) in &mut self.icons {
            let shows = near.contains(id);
            match icon {
                Icon::Own(p) if !shows => over.extend(p.texture.take()),
                Icon::Own(p) if p.texture.is_none() => wanted.push(p),
                Icon::Own(_) => {}
                Icon::Unknown => unknown_shows |= shows,
            }
        }
        if let Some(Some(p)) = &mut self.unknown_icon {
            if !unknown_shows {
                over.extend(p.texture.take());
            } else if p.texture.is_none() {
                wanted.push(p);
            }
        }
        (wanted, over)
    }

    /// The icons are let go: their textures.
    fn drop_icons(&mut self) -> Vec<TextureId> {
        let own = self.icons.drain().filter_map(|(_, i)| match i {
            Icon::Own(p) => p.texture,
            Icon::Unknown => None,
        });
        let mut textures: Vec<TextureId> = own.collect();
        if let Some(Some(p)) = self.unknown_icon.take() {
            textures.extend(p.texture);
        }
        textures
    }

    /// The pack of row `i` of a list.
    fn id(&self, side: Side, i: usize) -> Option<String> {
        self.shown[side as usize].get(i).cloned()
    }
}

/// Draws the screen, or the question over it.
pub(super) fn draw(
    view: Option<&PacksView>,
    shapes: &mut ruthenium_ui::modern::ShapeList,
    text: &mut ruthenium_ui::text::TextList,
    atlas: Option<&ruthenium_ui::text::GlyphAtlas>,
) {
    let Some(view) = view else { return };
    match &view.question {
        Some((_, form)) => form.draw(shapes, text, atlas),
        None => view.ui.draw(shapes, text, atlas),
    }
}

/// A question's form: its title, message lines and buttons (`Yes`/`No`, or one way
/// back).
fn question_form(
    scale: UiScale,
    fonts: &ruthenium_ui::text::Fonts,
    title: &str,
    message: Vec<String>,
    notice: bool,
) -> Box<FormScreen> {
    let buttons = if notice {
        vec![button("Back", Action::Cancel)]
    } else {
        vec![button("Yes", Action::Confirm), button("No", Action::Cancel)]
    };
    Box::new(FormScreen::new(
        scale,
        fonts,
        FormSpec {
            title: title.into(),
            message,
            centre: Default::default(),
            code: None,
            fields: Vec::new(),
            buttons,
        },
    ))
}

impl Menu {
    /// Development: the title's Options at its Resources section, for a screenshot.
    pub fn open_packs_screen(&mut self, pixel_size: (u32, u32)) {
        let scale = self.layout(pixel_size);
        if !matches!(self.screen, Screen::Settings) {
            self.open_settings(scale, SettingsOf::Title);
        }
        let page = crate::settings::GAME
            .iter()
            .position(|g| g.0 == "Resources");
        if let (Some(s), Some(page)) = (&mut self.settings_screen, page) {
            s.turn_to(page);
        }
        self.packs_follow_window();
    }

    /// Where the packs' lists show: the Options window's Resources pane, while it shows.
    pub(super) fn packs_area(&self) -> Option<Rect> {
        if !matches!(self.screen, Screen::Settings) {
            return None;
        }
        self.settings_screen.as_ref()?.embedded_area()
    }

    /// The lists come with the Resources section and go (committed) with it, and follow
    /// the pane's place.
    pub(super) fn packs_follow_window(&mut self) {
        let area = self.packs_area();
        match (area, &mut self.packs.view) {
            (Some(a), None) => {
                if let Some(scale) = self.scale {
                    self.open_packs(scale, a);
                }
            }
            (Some(a), Some(view)) if view.ui.frame() != Some(a) => {
                view.ui.set_frame(Some(a), &self.fonts);
                view.stale = true;
            }
            (None, Some(_)) => self.commit_packs(),
            _ => {}
        }
    }

    /// Lists the packs in `area`: they are listed again (`PackSelectionScreen.reload`,
    /// `findNewPacks`).
    fn open_packs(&mut self, scale: UiScale, area: Rect) {
        // (Before the first frame, from `--packs-screen`: what was chosen is read first.)
        self.local_packs_start();
        let available = self.discover_packs();
        let Some(r) = &mut self.packs.repository else {
            return;
        };
        r.reload(available);
        let repository = r.clone();
        let mut ui = PacksScreen::new(scale, &self.fonts);
        ui.set_frame(Some(area), &self.fonts);
        ui.states
            .set_reduce_motion(self.settings.settings.reduce_motion);
        if let Some(f) = &self.packs.folder {
            // (`FolderRepositorySource` makes it as it lists it; Open Pack Folder opens it.)
            let _ = std::fs::create_dir_all(f);
        }
        let view = PacksView::new(ui, Model::new(repository), self.packs.folder.as_deref());
        self.packs.view = Some(Box::new(view));
        self.packs.pressed = false;
    }

    /// The lists go without `onClose` (`setScreen(null)`, as a server's close does):
    /// nothing is committed, the icons are let go.
    pub(super) fn closing_packs_dropped(&mut self) {
        let Some(mut view) = self.packs.view.take() else {
            return;
        };
        self.packs.icons_to_free.extend(view.drop_icons());
    }

    /// Leaving the section, Done or Escape (`onClose`): the model is committed, the
    /// choice saved, and the resources made again if it changed.
    pub(super) fn commit_packs(&mut self) {
        let Some(mut view) = self.packs.view.take() else {
            return;
        };
        let committed = view.model.commit().clone();
        self.packs.icons_to_free.extend(view.drop_icons());
        let changed = self
            .settings
            .settings
            .resource_packs
            .update_from(&committed);
        self.packs.repository = Some(committed);
        // (`updateResourcePacks` saves either way.)
        if self.packs.folder.is_some() {
            self.save_settings();
        }
        if changed {
            self.reload_resource_packs();
        }
    }

    /// The text the lists are in: the game's language once it is read (with the packs'
    /// in use), else vanilla's English for the packs' own few.
    fn packs_lang(&mut self) -> HashMap<String, String> {
        let mut lang: HashMap<String, String> = ENGLISH
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        if let Some(j) = &mut self.joiner
            && j.data_if_ready().is_some()
        {
            lang.extend(j.server_lang().iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        lang
    }

    /// The screen's frame: the folder watched, the lists made again when due, icons
    /// read and uploaded, the pointer and the motion.
    pub(super) fn packs_frame(
        &mut self,
        renderer: &mut Renderer,
        pointer: Option<(f32, f32)>,
        dt: f32,
    ) {
        self.packs_follow_window();
        for t in self.packs.icons_to_free.drain(..) {
            renderer.destroy_texture(t);
        }
        if self.packs_area().is_none() {
            return;
        }
        let now = Instant::now();
        let folder = self.packs.folder.clone();
        let Some(view) = self.packs.view.as_mut() else {
            return;
        };
        if let (Some((seen, next)), Some(folder)) = (&mut view.watch, &folder)
            && now >= *next
        {
            *next = now + WATCH_EVERY;
            let look = Watch::look(folder);
            if look != *seen {
                *seen = look;
                view.reload_at = Some(now + RELOAD_AFTER);
            }
        }
        if view.reload_at.is_some_and(|t| now >= t) {
            view.reload_at = None;
            self.packs_reload_lists();
        }
        let lang = self.packs_lang();
        let Some(view) = self.packs.view.as_mut() else {
            return;
        };
        // Icons: read a few a frame as their rows come near, uploaded with their levels.
        let near = view.near();
        let wanted: Vec<PackInfo> = near
            .iter()
            .filter(|id| !view.icons.contains_key(*id))
            .filter_map(|id| view.model.pack(id).cloned())
            .take(ICONS_A_FRAME)
            .collect();
        let game = self.joiner.as_ref().and_then(|j| j.game());
        for p in wanted {
            let own = match p.source {
                local_packs::Source::Vanilla => game
                    .as_deref()
                    .and_then(|g| local_packs::jar_icon(g, "pack.png")),
                _ => local_packs::icon(&p),
            };
            let icon = own.map_or(Icon::Unknown, |rgba| Icon::Own(Picture::new(rgba)));
            if matches!(icon, Icon::Unknown) {
                view.unknown_icon.get_or_insert_with(|| {
                    let rgba = local_packs::jar_icon(game.as_deref()?, local_packs::UNKNOWN_ICON);
                    rgba.map(Picture::new)
                });
            }
            view.icons.insert(p.id.clone(), icon);
        }
        let (wanted, over) = view.icons_follow(&near);
        for t in over {
            renderer.destroy_texture(t);
        }
        for p in wanted {
            // (One that failed for good has no levels any more: the initial shows.)
            if p.levels.is_empty() {
                continue;
            }
            let mips: Vec<&[u8]> = p.levels.iter().map(Vec::as_slice).collect();
            let desc = TextureDesc {
                mip_levels: mips.len() as u32,
                ..TextureDesc::rgba8(local_packs::ICON_SIZE, local_packs::ICON_SIZE)
            };
            match renderer.create_texture(desc, &mips, Arrival::NextFrame) {
                Ok(t) => p.texture = Some(t),
                Err(e) if e.try_again() => break,
                Err(e) => {
                    eprintln!("[ruthenium] pack icon upload: {e}");
                    p.levels.clear();
                }
            }
        }
        let ready = |t: TextureId| renderer.texture_ready(t).then(|| t.index());
        if view.stale {
            view.refresh(&self.fonts, &lang, ready);
        } else {
            for side in [Side::Available, Side::Selected] {
                let icons: Vec<Option<u32>> = view.shown[side as usize]
                    .iter()
                    .map(|id| view.icon_texture(id).and_then(ready))
                    .collect();
                view.ui.set_icons(side, icons);
            }
        }
        match &mut view.question {
            Some((_, form)) => {
                let hit = pointer.and_then(|(x, y)| form.hit(x, y));
                form.states.hover(hit);
                form.update(dt);
            }
            None => {
                view.ui.pointer(pointer);
                view.ui.update(dt);
            }
        }
    }

    /// Lists the packs again, keeping what was chosen on the screen
    /// (`PackSelectionScreen.reload`).
    fn packs_reload_lists(&mut self) {
        let available = self.discover_packs();
        if let Some(view) = &mut self.packs.view {
            view.model.find_new_packs(available);
            view.stale = true;
            // (`packIcons.clear()`: they are read again.)
            self.packs.icons_to_free.extend(view.drop_icons());
        }
    }

    /// Lays the screen (and its question) out again.
    pub(super) fn packs_layout(&mut self, scale: UiScale) {
        if let Some(view) = &mut self.packs.view {
            view.ui.layout(scale, &self.fonts);
            view.stale = true;
            if let Some((_, form)) = &mut view.question {
                form.layout(scale, &self.fonts);
            }
        }
    }

    /// What the screen asked for.
    fn packs_event(&mut self, e: PacksEvent) {
        let Some(view) = &mut self.packs.view else {
            return;
        };
        let scale = view.ui.scale;
        match e {
            PacksEvent::Select(i) => {
                let Some(id) = view.id(Side::Available, i) else {
                    return;
                };
                let Some(p) = view.model.pack(&id) else {
                    return;
                };
                if p.compatibility.is_compatible() {
                    view.model.select(&id);
                    view.keep = Some(id);
                    view.stale = true;
                } else {
                    // (`handlePackSelection`: asked first.)
                    let reason = p.compatibility.confirmation().to_owned();
                    let form = question_form(
                        scale,
                        &self.fonts,
                        "Are you sure you want to load this pack?",
                        vec![reason],
                        false,
                    );
                    view.question = Some((Question::Incompatible(id), form));
                }
            }
            PacksEvent::Unselect(i) => {
                let Some(id) = view.id(Side::Selected, i) else {
                    return;
                };
                if view.model.can_unselect(&id) {
                    view.model.unselect(&id);
                    view.keep = Some(id);
                    view.stale = true;
                }
            }
            PacksEvent::MoveUp(i) | PacksEvent::MoveDown(i) => {
                let Some(id) = view.id(Side::Selected, i) else {
                    return;
                };
                match e {
                    PacksEvent::MoveUp(_) if view.model.can_move_up(&id) => view.model.move_up(&id),
                    PacksEvent::MoveDown(_) if view.model.can_move_down(&id) => {
                        view.model.move_down(&id)
                    }
                    _ => return,
                }
                view.keep = Some(id);
                view.stale = true;
            }
            PacksEvent::Search => view.stale = true,
            PacksEvent::OpenFolder => {
                if let Some(f) = &self.packs.folder {
                    let _ = std::fs::create_dir_all(f);
                    if let Err(e) = ruthenium_platform::open_folder(f) {
                        eprintln!("[ruthenium] can't open {}: {e}", f.display());
                    }
                }
            }
            // (The window's Done: the lists are committed as it closes.)
            PacksEvent::Done => self.settings_event(SettingsEvent::Done),
        }
    }

    /// A question's answer (`yes`, or No, Back or Escape).
    fn packs_answer(&mut self, yes: bool) {
        let Some(view) = &mut self.packs.view else {
            return;
        };
        let Some((question, _)) = view.question.take() else {
            return;
        };
        match question {
            Question::Incompatible(id) if yes => {
                view.model.select(&id);
                view.keep = Some(id);
                view.stale = true;
            }
            Question::Drop(paths) if yes => self.packs_add(paths),
            _ => {}
        }
    }

    /// The dropped files were to be added (`onFilesDrop`'s yes): packs are copied into
    /// the folder and the lists made again; a link anywhere gets the symlink warning
    /// instead, and the entries that are no packs are listed.
    fn packs_add(&mut self, paths: Vec<PathBuf>) {
        let Some(folder) = self.packs.folder.clone() else {
            return;
        };
        let mut packs = Vec::new();
        let mut rejected = Vec::new();
        let mut links = false;
        for p in paths {
            match local_packs::detect(&p) {
                Detected::Pack { .. } => packs.push(p),
                Detected::Link => links = true,
                Detected::NotPack => {
                    eprintln!("[ruthenium] {}: not a pack", p.display());
                    rejected.push(p);
                }
            }
        }
        let scale = match &self.packs.view {
            Some(v) => v.ui.scale,
            None => return,
        };
        if links {
            let form = question_form(
                scale,
                &self.fonts,
                "Added pack(s) contain(s) symbolic links",
                vec![format!(
                    "Loading packs with symbolic links can be unsafe if you don't know exactly what you are doing. Please visit {SYMLINK_HELP} to learn more."
                )],
                true,
            );
            if let Some(v) = &mut self.packs.view {
                v.question = Some((Question::Notice, form));
            }
            return;
        }
        if !packs.is_empty() {
            let _ = std::fs::create_dir_all(&folder);
            if !local_packs::copy_packs(&packs, &folder) {
                // (`SystemToast.onPackCopyFailure`.)
                let folder = folder.display().to_string();
                self.system_toast(
                    SystemToastId::PackCopyFailure,
                    "Failed to copy packs",
                    Some(&folder),
                );
            }
            self.packs_reload_lists();
        }
        if !rejected.is_empty() {
            let form = question_form(
                scale,
                &self.fonts,
                "Non-pack entries",
                vec![
                    "The following entries were not valid packs and were not copied:".into(),
                    format!(" {}", local_packs::names(&rejected)),
                ],
                true,
            );
            if let Some(v) = &mut self.packs.view {
                v.question = Some((Question::Notice, form));
            }
        }
    }

    /// Files were dropped on the window: only the packs' lists take them
    /// (`Screen.onFilesDrop`), asking first.
    pub fn files_dropped(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.packs_area().is_none() || self.packs.folder.is_none() {
            return;
        }
        let Some(view) = &mut self.packs.view else {
            return;
        };
        let names = local_packs::names(&paths);
        let form = question_form(
            view.ui.scale,
            &self.fonts,
            "Do you want to add the following packs to Minecraft?",
            vec![names],
            false,
        );
        view.question = Some((Question::Drop(paths), form));
    }

    /// A key on the screen (or its question).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn packs_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        shift: bool,
        shortcut: bool,
        nav: Option<Key>,
        clipboard: &dyn Clipboard,
    ) {
        let Some(view) = &mut self.packs.view else {
            return;
        };
        if let Some((_, form)) = &mut view.question {
            let answer = match scancode {
                SCANCODE_ESCAPE if down && !repeat => Some(false),
                _ if nav.is_some() || matches!(scancode, SCANCODE_LEFT | SCANCODE_RIGHT) => {
                    let key = nav.unwrap_or(if scancode == SCANCODE_LEFT {
                        Key::Previous
                    } else {
                        Key::Next
                    });
                    form.states
                        .key(key, down)
                        .map(|i| form.buttons[i].action == Action::Confirm)
                }
                SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => form
                    .states
                    .key(Key::Activate, down)
                    .map(|i| form.buttons[i].action == Action::Confirm),
                _ => None,
            };
            if let Some(yes) = answer {
                self.clicks += 1;
                self.packs_answer(yes);
            }
            return;
        }
        let ui = &mut view.ui;
        // The search's editing keys while it has them.
        if ui.searching() && down {
            let fonts = &self.fonts;
            let e = match scancode {
                SCANCODE_BACKSPACE => ui.edit_search(fonts, |f| f.backspace(shortcut)),
                SCANCODE_DELETE => ui.edit_search(fonts, |f| f.delete(shortcut)),
                SCANCODE_LEFT => ui.edit_search(fonts, |f| f.step(false, shortcut, shift)),
                SCANCODE_RIGHT => ui.edit_search(fonts, |f| f.step(true, shortcut, shift)),
                SCANCODE_HOME => ui.edit_search(fonts, |f| f.home(shift)),
                SCANCODE_END => ui.edit_search(fonts, |f| f.end(shift)),
                super::SCANCODE_A if shortcut => ui.edit_search(fonts, |f| f.select_all()),
                SCANCODE_V if shortcut => {
                    let line = clipboard.get().unwrap_or_default();
                    let line = line.lines().next().unwrap_or_default().to_owned();
                    ui.edit_search(fonts, |f| f.insert(&line))
                }
                _ => None,
            };
            if matches!(
                scancode,
                SCANCODE_BACKSPACE
                    | SCANCODE_DELETE
                    | SCANCODE_LEFT
                    | SCANCODE_RIGHT
                    | SCANCODE_HOME
                    | SCANCODE_END
            ) || (shortcut && matches!(scancode, super::SCANCODE_A | SCANCODE_V))
            {
                if let Some(e) = e {
                    self.packs_event(e);
                }
                return;
            }
            // (Space types a space: its text comes on its own.)
            if scancode == SCANCODE_SPACE {
                return;
            }
        }
        let key = match scancode {
            SCANCODE_ESCAPE if !repeat => PacksKey::Back,
            SCANCODE_TAB if shift => PacksKey::Previous,
            SCANCODE_TAB => PacksKey::Next,
            SCANCODE_UP => PacksKey::Up,
            SCANCODE_DOWN => PacksKey::Down,
            SCANCODE_LEFT => PacksKey::Left,
            SCANCODE_RIGHT => PacksKey::Right,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => PacksKey::Activate,
            _ => return,
        };
        if let Some(e) = ui.key(key, down, shift) {
            if matches!(e, PacksEvent::OpenFolder | PacksEvent::Done) {
                self.clicks += 1;
            }
            self.packs_event(e);
        }
    }

    /// The left button went down or up at `(ux, uy)` (UI units).
    pub(super) fn packs_button(&mut self, down: bool, ux: f32, uy: f32) {
        let Some(view) = &mut self.packs.view else {
            return;
        };
        if let Some((_, form)) = &mut view.question {
            if down {
                form.mouse_down(ux, uy, false);
            } else if let Some(a) = form.mouse_up(ux, uy) {
                self.clicks += 1;
                self.packs_answer(a == Action::Confirm);
            }
            return;
        }
        if let Some(e) = view.ui.mouse(down, ux, uy) {
            self.clicks += 1;
            self.packs_event(e);
        }
    }

    pub(super) fn packs_wheel(&mut self, notches: f32) {
        if let Some(view) = &mut self.packs.view
            && view.question.is_none()
        {
            view.ui.wheel(notches);
        }
    }

    /// Typed text, for the search.
    pub(super) fn packs_text(&mut self, text: &str) {
        let Some(view) = &mut self.packs.view else {
            return;
        };
        if view.question.is_none()
            && let Some(e) = view.ui.text_input(text, &self.fonts)
        {
            self.packs_event(e);
        }
    }

    /// Whether the lists take typed text (their search has the keys, not the window's).
    pub(super) fn packs_wants_text(&self) -> bool {
        self.packs_area().is_some()
            && !self
                .settings_screen
                .as_ref()
                .is_some_and(|s| s.wants_text())
            && self
                .packs
                .view
                .as_ref()
                .is_some_and(|v| v.question.is_none() && v.ui.searching())
    }

    /// Whether one of vanilla's questions is over the lists.
    pub(super) fn packs_asking(&self) -> bool {
        self.packs_area().is_some()
            && self
                .packs
                .view
                .as_ref()
                .is_some_and(|v| v.question.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Accounts;
    use crate::settings::SettingsFile;

    fn pack(dir: &std::path::Path, name: &str, format: i32) {
        let p = dir.join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("pack.mcmeta"),
            if format > ruthenium_assets::pack_meta::LAST_PRE_MINOR {
                format!(
                    r#"{{"pack":{{"description":"{name} here","min_format":{format},"max_format":{format}}}}}"#
                )
            } else {
                format!(r#"{{"pack":{{"description":"{name} here","pack_format":{format}}}}}"#)
            },
        )
        .unwrap();
    }

    fn menu(folder: &std::path::Path) -> Menu {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.set_pack_folder(Some(folder.to_owned()));
        m.open_packs_screen((1600, 900));
        assert!(matches!(m.screen, Screen::Settings) && m.packs.view.is_some());
        m
    }

    fn lists(m: &Menu) -> [Vec<String>; 2] {
        m.packs.view.as_ref().unwrap().shown.clone()
    }

    fn refresh(m: &mut Menu) {
        let lang = m.packs_lang();
        let v = m.packs.view.as_mut().unwrap();
        v.refresh(&m.fonts, &lang, |_| None);
    }

    /// Only the rows in view or nearly have their icons on the GPU, and the packs without
    /// one share vanilla's; everything goes with the lists.
    #[test]
    fn icons_are_on_the_gpu_for_the_rows_in_view_only() {
        let dir = tempfile::tempdir().unwrap();
        let format = ruthenium_assets::pack_meta::Format::game().major;
        for i in 0..60 {
            pack(dir.path(), &format!("p{i:02}"), format);
        }
        let mut m = menu(dir.path());
        refresh(&mut m);
        let view = m.packs.view.as_mut().unwrap();
        // Every other pack has an icon.
        for (i, id) in view.shown[0].clone().into_iter().enumerate() {
            let icon = match i % 2 {
                0 => Icon::Own(Picture::new(vec![7; 64 * 64 * 4])),
                _ => Icon::Unknown,
            };
            view.icons.insert(id, icon);
        }
        view.unknown_icon = Some(Some(Picture::new(vec![9; 64 * 64 * 4])));
        let upload = |view: &mut PacksView| {
            let near = view.near();
            let (wanted, over) = view.icons_follow(&near);
            let n = wanted.len();
            for p in wanted {
                p.texture = Some(TextureId::MISSING);
            }
            (near, n, over.len())
        };
        let (near, made, over) = upload(view);
        let packs = near.iter().filter(|id| *id != "vanilla").count();
        assert!((6..20).contains(&packs), "{packs} rows in view");
        // One for each second pack, and one for all the others.
        assert_eq!((made, over), (packs.div_ceil(2) + 1, 0));
        assert!(
            near[..packs]
                .iter()
                .all(|id| view.icon_texture(id).is_some())
        );
        assert_eq!(view.icon_texture("file/p58"), None);
        assert_eq!(upload(view).1, 0, "nothing twice");
        // At the other end: those from here go, the shared one stays.
        let own = made - 1;
        let a = view.ui.frame().unwrap();
        view.ui.pointer(Some((a.x + 60.0, a.y + 0.6 * a.h)));
        view.ui.wheel(-1000.0);
        for _ in 0..600 {
            view.ui.update(0.1);
        }
        let (near, _, over) = upload(view);
        assert!(near.iter().any(|id| id == "file/p59"));
        assert_eq!(over, own);
        assert_eq!(view.icon_texture("file/p00"), None);
        assert!(view.icon_texture("file/p58").is_some());
        let on_gpu = 1 + view
            .icons
            .values()
            .filter(|i| matches!(i, Icon::Own(p) if p.texture.is_some()))
            .count();
        m.closing_packs_dropped();
        assert_eq!(m.packs.icons_to_free.len(), on_gpu);
    }

    /// Taking packs in and out and moving them changes nothing until Done; Done keeps the
    /// choice in the settings and asks for the resources with it; Done again, with
    /// nothing changed, asks for nothing.
    #[test]
    fn done_keeps_the_choice_and_reloads_only_if_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let format = ruthenium_assets::pack_meta::Format::game().major;
        pack(dir.path(), "a", format);
        pack(dir.path(), "b", format);
        let mut m = menu(dir.path());
        refresh(&mut m);
        assert_eq!(
            lists(&m),
            [
                vec!["file/a".to_owned(), "file/b".into()],
                vec!["vanilla".into()]
            ]
        );
        m.packs_event(PacksEvent::Select(1));
        m.packs_event(PacksEvent::Select(0));
        refresh(&mut m);
        assert_eq!(lists(&m)[1], ["file/a", "file/b", "vanilla"]);
        m.packs_event(PacksEvent::MoveDown(0));
        refresh(&mut m);
        assert_eq!(lists(&m)[1], ["file/b", "file/a", "vanilla"]);
        assert!(m.settings.settings.resource_packs.packs.is_empty());
        assert!(m.packs.wanted.is_empty());
        // Done is the window's: it closes, the lists committed.
        m.packs_event(PacksEvent::Done);
        assert!(matches!(m.screen, Screen::Title) && m.packs.view.is_none());
        assert_eq!(
            m.settings.settings.resource_packs.packs,
            ["vanilla", "file/a", "file/b"]
        );
        let r = m.packs.wanted.last().expect("a reload");
        assert!(r.force && r.session == 0);
        let ids: Vec<&str> = r.local.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["vanilla", "file/a", "file/b"]);
        m.packs.wanted.clear();
        m.open_packs_screen((1600, 900));
        m.packs_event(PacksEvent::Done);
        assert!(m.packs.wanted.is_empty(), "nothing changed");
        // Another section: the lists go, committed as by Done; back, they come again.
        m.open_packs_screen((1600, 900));
        refresh(&mut m);
        // (The top one, b, goes.)
        m.packs_event(PacksEvent::Unselect(0));
        m.settings_screen.as_mut().unwrap().turn_to(0);
        m.packs_follow_window();
        assert!(m.packs.view.is_none() && matches!(m.screen, Screen::Settings));
        assert_eq!(
            m.settings.settings.resource_packs.packs,
            ["vanilla", "file/a"]
        );
        assert!(!m.packs.wanted.is_empty());
        m.open_packs_screen((1600, 900));
        assert!(m.packs.view.is_some());
    }

    /// Whatever takes the Options window's place, picks not yet confirmed go with it:
    /// nothing is chosen, nothing is made again. The settings changed there stay.
    #[test]
    fn picks_not_confirmed_go_when_another_screen_comes() {
        use ruthenium_protocol::dialog::Dialog;
        use ruthenium_protocol::nbt::{Compound, Tag};
        let dir = tempfile::tempdir().unwrap();
        let format = ruthenium_assets::pack_meta::Format::game().major;
        pack(dir.path(), "a", format);
        let dialog = || {
            let mut c = Compound::new();
            c.put("type", Tag::String("notice".into()));
            c.put("title", Tag::String("t".into()));
            std::sync::Arc::new(Dialog::from_tag(&Tag::Compound(c)).unwrap())
        };
        type Way<'a> = (&'a str, &'a dyn Fn(&mut Menu));
        let ways: [Way; 7] = [
            ("a container", &|m| m.container_opened()),
            ("a dialog", &|m| m.dialog_test_show(dialog(), false)),
            ("a book", &|m| m.book_open_view(std::sync::Arc::new([]))),
            ("the world", &|m| m.enter_game()),
            ("the connecting screen", &|m| m.reconfiguring()),
            ("the server closing it", &|m| m.closing_server_closed()),
            ("the session left", &|m| m.leave()),
        ];
        for (what, way) in ways {
            let mut m = menu(dir.path());
            m.settings_of = SettingsOf::Game;
            refresh(&mut m);
            m.packs_event(PacksEvent::Select(0));
            refresh(&mut m);
            assert_eq!(lists(&m)[1], ["file/a", "vanilla"]);
            m.packs.wanted.clear();
            way(&mut m);
            // The next frame.
            m.packs_follow_window();
            assert!(!matches!(m.screen, Screen::Settings), "{what}");
            assert!(m.packs.view.is_none(), "{what}");
            assert!(m.settings_screen.is_none(), "{what}");
            assert!(
                m.settings.settings.resource_packs.packs.is_empty(),
                "{what}"
            );
            assert!(m.packs.wanted.is_empty(), "{what}");
            let repository = m.packs.repository.as_ref().unwrap();
            assert_eq!(repository.selected(), ["vanilla"], "{what}");
        }
    }

    /// An incompatible pack is asked about first; No leaves it, Yes takes it in; the
    /// search narrows both lists.
    #[test]
    fn an_incompatible_pack_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        pack(dir.path(), "old", 4);
        pack(
            dir.path(),
            "other",
            ruthenium_assets::pack_meta::Format::game().major,
        );
        let mut m = menu(dir.path());
        refresh(&mut m);
        m.packs_event(PacksEvent::Select(0));
        let q = &m.packs.view.as_ref().unwrap().question;
        assert!(matches!(q, Some((Question::Incompatible(id), _)) if id == "file/old"));
        m.packs_answer(false);
        refresh(&mut m);
        assert_eq!(lists(&m)[1], ["vanilla"]);
        m.packs_event(PacksEvent::Select(0));
        m.packs_answer(true);
        refresh(&mut m);
        assert_eq!(lists(&m)[1], ["file/old", "vanilla"]);
        m.packs.view.as_mut().unwrap().ui.focus_search();
        m.packs_text("oth");
        refresh(&mut m);
        assert_eq!(lists(&m), [vec!["file/other".to_owned()], vec![]]);
    }

    /// Dropped files are asked about, then packs are copied in and listed, and what is
    /// no pack is listed in a notice.
    #[test]
    fn dropped_packs_are_asked_about_and_copied() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("resourcepacks");
        let from = dir.path().join("from");
        pack(
            &from,
            "dropped",
            ruthenium_assets::pack_meta::Format::game().major,
        );
        std::fs::write(from.join("notes.txt"), "no pack").unwrap();
        let mut m = menu(&folder);
        m.files_dropped(vec![from.join("dropped"), from.join("notes.txt")]);
        assert!(matches!(
            m.packs.view.as_ref().unwrap().question,
            Some((Question::Drop(_), _))
        ));
        m.packs_answer(true);
        assert!(folder.join("dropped/pack.mcmeta").is_file());
        assert!(!folder.join("notes.txt").exists());
        assert!(matches!(
            m.packs.view.as_ref().unwrap().question,
            Some((Question::Notice, _))
        ));
        refresh(&mut m);
        assert_eq!(lists(&m)[0], ["file/dropped"]);
        // Not on another screen.
        m.packs_answer(false);
        m.packs_event(PacksEvent::Done);
        m.files_dropped(vec![from.join("dropped")]);
        assert!(m.packs.view.is_none());
    }
}
