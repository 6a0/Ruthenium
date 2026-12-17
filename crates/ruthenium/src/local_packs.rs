//! The player's own resource packs: the packs folder (`<data dir>/resourcepacks`), what
//! vanilla lists of it and of the game's built-in packs, the selection as vanilla's
//! `PackRepository`, `PackSelectionModel` and `Options` keep and change it, the packs'
//! icons, the files dropped on the packs screen, and the watch kept on the folder while the
//! screen is open.
//!
//! Nothing is imported from the launcher's `resourcepacks` folder or its `options.txt`:
//! the packs are the ones the player puts in this client's own folder.
//!
//! A pack is identified as vanilla identifies it: `vanilla`, the built-ins by their file's
//! name (`programmer_art`, `high_contrast`), a folder's pack as `file/<name>`, a server's
//! as `server/<n>/<id>`. Lists of selected packs are lowest first, as the repository keeps
//! them; the screen's Selected list is the other way up.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use ruthenium_assets::Limits;
use ruthenium_assets::image::{Image, alpha, blue, green, red};
use ruthenium_assets::pack_meta::{Compatibility, read_listing};
use ruthenium_assets::zip::Zip;
use serde_json::Value;

/// The packs folder's name in the data folder (`Minecraft.resourcePackDirectory`).
pub const FOLDER: &str = "resourcepacks";
/// The game's own pack.
pub const VANILLA: &str = "vanilla";
/// Bytes of a `pack.mcmeta` read for the screen.
const MAX_MCMETA_BYTES: u64 = 4 << 20;
/// Bytes of a `pack.png` read, and the largest side decoded: the screen shows it 32
/// GUI pixels wide (vanilla reads any size; a larger one shows as having none).
const MAX_ICON_BYTES: u64 = 4 << 20;
const MAX_ICON_SIDE: u32 = 1024;
/// The side of the icons as they are kept: scaled to it, as vanilla draws them at 32 GUI
/// pixels (any size, stretched) and the GUI scale doubles that on most screens.
pub const ICON_SIZE: u32 = 64;
/// Folders deep the copy of a dropped pack goes, and entries walked while looking for
/// links in a folder pack: past them, it is no pack (a real pack is a few deep).
const MAX_DEPTH: usize = 64;
const MAX_WALK: usize = 1 << 20;

/// Where a pack comes from (`PackSource`), which decides how its description is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// The game's own pack.
    Vanilla,
    /// The game's built-in packs (`PackSource.BUILT_IN`, "(built-in)").
    BuiltIn,
    /// The packs folder (`PackSource.DEFAULT`).
    Folder,
    /// A server's (`PackSource.SERVER`, "(server)").
    Server,
}

/// `Pack.Position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Position {
    Top,
    Bottom,
}

impl Position {
    fn opposite(self) -> Position {
        match self {
            Position::Top => Position::Bottom,
            Position::Bottom => Position::Top,
        }
    }
}

/// `PackSelectionConfig`: whether a pack can't be deselected, where it goes when it is
/// selected, and whether it stays there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Config {
    pub required: bool,
    pub position: Position,
    pub fixed: bool,
}

impl Config {
    /// `ClientPackSource.VANILLA_SELECTION_CONFIG` (ClientPackSource.java:39): required,
    /// at the bottom, but movable.
    pub const VANILLA: Config = Config {
        required: true,
        position: Position::Bottom,
        fixed: false,
    };
    /// The built-in packs' and the folder's (ClientPackSource.java:40,
    /// FolderRepositorySource.java:30).
    pub const OPTIONAL: Config = Config {
        required: false,
        position: Position::Top,
        fixed: false,
    };
    /// A server's (`DOWNLOADED_PACK_SELECTION`, DownloadedPackSource.java:53).
    pub const SERVER: Config = Config {
        required: true,
        position: Position::Top,
        fixed: true,
    };
}

/// A pack vanilla lists.
#[derive(Debug, Clone, PartialEq)]
pub struct PackInfo {
    pub id: String,
    /// Its title: a text component (`resourcePack.vanilla.name`, a built-in's name, the
    /// folder's file name as literal text).
    pub title: Value,
    /// What it says of itself (`pack.description`), not yet decorated with its source.
    pub description: Value,
    pub source: Source,
    pub compatibility: Compatibility,
    pub config: Config,
    /// Its folder or zip file (none: the game's own pack, or a server's).
    pub path: Option<PathBuf>,
}

impl PackInfo {
    /// The game's own pack (`ClientPackSource.VANILLA_PACK_INFO`).
    pub fn vanilla() -> PackInfo {
        PackInfo {
            id: VANILLA.into(),
            title: serde_json::json!({"translate": "resourcePack.vanilla.name"}),
            description: serde_json::json!({"translate": "resourcePack.vanilla.description"}),
            source: Source::Vanilla,
            compatibility: Compatibility::Compatible,
            config: Config::VANILLA,
            path: None,
        }
    }

    /// The description as the packs screen shows it: decorated with the pack's source
    /// (`PackSource.decorate`: `pack.nameAndSource`, PackSource.java:9-13,40-42).
    pub fn extended_description(&self) -> Value {
        let source = match self.source {
            Source::BuiltIn => "pack.source.builtin",
            Source::Server => "pack.source.server",
            // The game's own pack is BUILT_IN too (ClientPackSource.java:36-38).
            Source::Vanilla => "pack.source.builtin",
            Source::Folder => return self.description.clone(),
        };
        serde_json::json!({
            "translate": "pack.nameAndSource",
            "with": [self.description.clone(), {"translate": source}],
            "color": "gray",
        })
    }

    /// The title in English, for the Resource Packs readout and the logs.
    pub fn title_text(&self) -> String {
        title_text(&self.title)
    }
}

/// A title in English: the three vanilla translates, else the literal text.
fn title_text(title: &Value) -> String {
    match title.get("translate").and_then(Value::as_str) {
        Some("resourcePack.vanilla.name") => "Default".into(),
        Some("resourcePack.programmer_art.name") => "Programmer Art".into(),
        Some("resourcePack.high_contrast.name") => "High Contrast".into(),
        Some("resourcePack.server.name") => "World Specific Resources".into(),
        Some(other) => other.into(),
        None => title.as_str().unwrap_or_default().to_owned(),
    }
}

/// Java's `String.compareTo`: by UTF-16 code units (`PackRepository`'s TreeMap).
pub fn java_order(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `Pack.Position.insert` (Pack.java:229-257): where `id` goes into `list`, past the
/// fixed packs that hold `position` at that end; `reverse`: the list is top first.
fn insert(
    list: &mut Vec<String>,
    id: String,
    position: Position,
    reverse: bool,
    config: impl Fn(&str) -> Config,
) {
    let end = if reverse {
        position.opposite()
    } else {
        position
    };
    let holds = |p: &String| {
        let c = config(p);
        c.fixed && c.position == position
    };
    match end {
        Position::Bottom => {
            let at = list.iter().position(|p| !holds(p)).unwrap_or(list.len());
            list.insert(at, id);
        }
        Position::Top => {
            let at = list.iter().rposition(|p| !holds(p)).map_or(0, |i| i + 1);
            list.insert(at, id);
        }
    }
}

/// `PackRepository`: the packs listed (by id, in Java's order) and those selected
/// (lowest first).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Repository {
    available: Vec<PackInfo>,
    selected: Vec<String>,
}

impl Repository {
    /// The packs `available` (a later one of an id over an earlier one, as the
    /// repository's map has it), none selected yet.
    pub fn new(available: Vec<PackInfo>) -> Repository {
        let mut r = Repository::default();
        r.set_available(available);
        r.selected = r.rebuild_selected(&[]);
        r
    }

    fn set_available(&mut self, available: Vec<PackInfo>) {
        let mut sorted: Vec<PackInfo> = Vec::with_capacity(available.len());
        for p in available {
            match sorted.binary_search_by(|q| java_order(&q.id, &p.id)) {
                Ok(i) => sorted[i] = p,
                Err(i) => sorted.insert(i, p),
            }
        }
        self.available = sorted;
    }

    pub fn get(&self, id: &str) -> Option<&PackInfo> {
        self.available
            .binary_search_by(|p| java_order(&p.id, id))
            .ok()
            .map(|i| &self.available[i])
    }

    /// The selected packs' ids, lowest first.
    #[cfg(test)]
    pub fn selected(&self) -> &[String] {
        &self.selected
    }

    /// The selected packs, lowest first.
    pub fn selected_packs(&self) -> impl DoubleEndedIterator<Item = &PackInfo> {
        self.selected.iter().filter_map(|id| self.get(id))
    }

    fn config(&self, id: &str) -> Config {
        self.get(id).map_or(Config::OPTIONAL, |p| p.config)
    }

    /// `rebuildSelected` (PackRepository.java:139-149): the ids listed, then each required
    /// pack not among them at its end.
    fn rebuild_selected(&self, ids: &[String]) -> Vec<String> {
        let mut out: Vec<String> = ids
            .iter()
            .filter(|id| self.get(id).is_some())
            .cloned()
            .collect();
        for p in &self.available {
            if p.config.required && !out.contains(&p.id) {
                let config = |id: &str| self.config(id);
                insert(&mut out, p.id.clone(), p.config.position, false, config);
            }
        }
        out
    }

    /// `setSelected`.
    pub fn set_selected(&mut self, ids: &[String]) {
        self.selected = self.rebuild_selected(ids);
    }

    /// `reload`: the packs listed anew, those selected kept that still are.
    pub fn reload(&mut self, available: Vec<PackInfo>) {
        let selected = std::mem::take(&mut self.selected);
        self.set_available(available);
        self.selected = self.rebuild_selected(&selected);
    }
}

/// `PackSelectionModel`: the screen's two lists, Selected top first and Available, over
/// a repository. As vanilla's, each list holds the packs as they were listed when they
/// came into it: a pack still selected after the folder is read again keeps what it was
/// (`findNewPacks` keeps the old `Pack`s, PackSelectionModel.java:58-63), though the
/// repository's selection is of the new ones.
#[derive(Debug, Clone)]
pub struct Model {
    repository: Repository,
    selected: Vec<PackInfo>,
    unselected: Vec<PackInfo>,
}

impl Model {
    pub fn new(repository: Repository) -> Model {
        let selected: Vec<PackInfo> = repository.selected_packs().rev().cloned().collect();
        let unselected = repository
            .available
            .iter()
            .filter(|p| !selected.iter().any(|s| s.id == p.id))
            .cloned()
            .collect();
        Model {
            repository,
            selected,
            unselected,
        }
    }

    /// Selected, the top one first.
    pub fn selected(&self) -> &[PackInfo] {
        &self.selected
    }

    /// Available, in id order but for those moved there since.
    pub fn unselected(&self) -> &[PackInfo] {
        &self.unselected
    }

    /// A pack of either list, as that list has it.
    pub fn pack(&self, id: &str) -> Option<&PackInfo> {
        self.selected
            .iter()
            .chain(&self.unselected)
            .find(|p| p.id == id)
    }

    #[cfg(test)]
    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.iter().any(|s| s.id == id)
    }

    pub fn can_select(&self, id: &str) -> bool {
        self.unselected.iter().any(|s| s.id == id)
    }

    pub fn can_unselect(&self, id: &str) -> bool {
        self.selected
            .iter()
            .any(|s| s.id == id && !s.config.required)
    }

    /// The list `id` is in, and where.
    fn place(&self, id: &str) -> Option<(&[PackInfo], usize)> {
        let find = |l: &[PackInfo]| l.iter().position(|s| s.id == id);
        find(&self.selected)
            .map(|i| (self.selected.as_slice(), i))
            .or_else(|| find(&self.unselected).map(|i| (self.unselected.as_slice(), i)))
    }

    /// `canMoveUp`: not first, and not under a fixed pack.
    pub fn can_move_up(&self, id: &str) -> bool {
        self.place(id)
            .is_some_and(|(l, i)| i > 0 && !l[i - 1].config.fixed)
    }

    /// `canMoveDown`.
    pub fn can_move_down(&self, id: &str) -> bool {
        self.place(id)
            .is_some_and(|(l, i)| i + 1 < l.len() && !l[i + 1].config.fixed)
    }

    /// Whether the screen shows the pack's arrows on hover (`showHoverOverlay`,
    /// TransferableSelectionList.java:237-239): all but the fixed and required ones (a
    /// server's).
    pub fn shows_overlay(&self, id: &str) -> bool {
        self.pack(id)
            .is_some_and(|p| !p.config.fixed || !p.config.required)
    }

    /// `toggleSelection`: from one list to the other, at its end
    /// (`Position.insert` the other way up), and the repository told.
    fn toggle(&mut self, id: &str) {
        let into_selected = !self.is_selected(id);
        let (from, to) = if into_selected {
            (&mut self.unselected, &mut self.selected)
        } else {
            (&mut self.selected, &mut self.unselected)
        };
        let Some(i) = from.iter().position(|p| p.id == id) else {
            return;
        };
        let pack = from.remove(i);
        insert_pack(to, pack);
        self.update_repository();
    }

    pub fn select(&mut self, id: &str) {
        if self.can_select(id) {
            self.toggle(id);
        }
    }

    pub fn unselect(&mut self, id: &str) {
        if self.can_unselect(id) {
            self.toggle(id);
        }
    }

    fn shift(&mut self, id: &str, up: bool) {
        let list = if self.is_selected(id) {
            &mut self.selected
        } else {
            &mut self.unselected
        };
        if let Some(i) = list.iter().position(|s| s.id == id) {
            let to = if up { i - 1 } else { i + 1 };
            let p = list.remove(i);
            list.insert(to, p);
        }
    }

    pub fn move_up(&mut self, id: &str) {
        if self.can_move_up(id) {
            self.shift(id, true);
        }
    }

    pub fn move_down(&mut self, id: &str) {
        if self.can_move_down(id) {
            self.shift(id, false);
        }
    }

    fn update_repository(&mut self) {
        let lowest_first: Vec<String> = self.selected.iter().rev().map(|p| p.id.clone()).collect();
        self.repository.set_selected(&lowest_first);
    }

    /// `findNewPacks`: the packs listed anew; those selected stay where they are (if
    /// they still are listed), the rest are Available in id order.
    pub fn find_new_packs(&mut self, available: Vec<PackInfo>) {
        self.repository.reload(available);
        let repo = &self.repository;
        self.selected.retain(|p| repo.get(&p.id).is_some());
        self.unselected = repo
            .available
            .iter()
            .filter(|p| !self.selected.iter().any(|s| s.id == p.id))
            .cloned()
            .collect();
    }

    /// `commit`: the repository given the screen's selection.
    pub fn commit(&mut self) -> &Repository {
        self.update_repository();
        &self.repository
    }
}

/// `Position.insert` of `pack` into a list of the model's (top first, so the other way
/// up), by the configs of the packs as that list holds them.
fn insert_pack(list: &mut Vec<PackInfo>, pack: PackInfo) {
    let position = pack.config.position;
    let mut ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
    let configs: Vec<(String, Config)> = list.iter().map(|p| (p.id.clone(), p.config)).collect();
    let config = |id: &str| {
        configs
            .iter()
            .find(|(i, _)| i == id)
            .map_or(Config::OPTIONAL, |(_, c)| *c)
    };
    insert(&mut ids, pack.id.clone(), position, true, config);
    let at = ids.iter().position(|i| *i == pack.id).unwrap_or(list.len());
    list.insert(at, pack);
}

/// The selection as `options.txt` keeps it (`resourcePacks`, `incompatibleResourcePacks`),
/// here in `client.toml`'s `[resource_packs]`: the packs chosen lowest first (the fixed
/// ones never), and those of them chosen though incompatible.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub packs: Vec<String>,
    pub incompatible: Vec<String>,
}

impl Selection {
    /// `Options.loadSelectedResourcePacks` (Options.java:1503-1527): the repository's
    /// selection made from these lists, and what of them is gone dropped from them: a pack
    /// that isn't listed, an incompatible one not accepted as such; one accepted as
    /// incompatible that now is compatible leaves that list (and, as in vanilla, is not
    /// selected this time).
    pub fn load_into(&mut self, repository: &mut Repository) {
        let mut chosen: Vec<String> = Vec::new();
        let mut kept = Vec::with_capacity(self.packs.len());
        for id in std::mem::take(&mut self.packs) {
            let pack = repository.get(&id).or_else(|| {
                (!id.starts_with("file/"))
                    .then(|| repository.get(&format!("file/{id}")))
                    .flatten()
            });
            let Some(pack) = pack else {
                eprintln!(
                    "[packs] {id} is in the selection but doesn't seem to exist any more: dropped"
                );
                continue;
            };
            let compatible = pack.compatibility.is_compatible();
            let accepted = self.incompatible.contains(&id);
            if !compatible && !accepted {
                eprintln!("[packs] {id} is no longer compatible: dropped from the selection");
                continue;
            }
            if compatible && accepted {
                eprintln!("[packs] {id} is compatible now: dropped from the incompatible ones");
                // (`List.remove`: the first of it only.)
                if let Some(i) = self.incompatible.iter().position(|i| *i == id) {
                    self.incompatible.remove(i);
                }
            } else if !chosen.contains(&pack.id) {
                chosen.push(pack.id.clone());
            }
            kept.push(id);
        }
        self.packs = kept;
        repository.set_selected(&chosen);
    }

    /// `Options.updateResourcePacks` (Options.java:1068-1087): the lists made from the
    /// repository's selection; whether the packs chosen changed (then the resources are
    /// made again).
    pub fn update_from(&mut self, repository: &Repository) -> bool {
        let old = std::mem::take(&mut self.packs);
        self.incompatible.clear();
        for p in repository.selected_packs() {
            if !p.config.fixed {
                self.packs.push(p.id.clone());
                if !p.compatibility.is_compatible() {
                    self.incompatible.push(p.id.clone());
                }
            }
        }
        self.packs != old
    }

    /// The selection as `client.toml` keeps it.
    pub fn parse(t: Option<&toml::Table>) -> Selection {
        let list = |key: &str| -> Vec<String> {
            t.and_then(|t| t.get(key))
                .and_then(toml::Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        Selection {
            packs: list("selected"),
            incompatible: list("incompatible"),
        }
    }

    pub fn toml_section(&self) -> String {
        let list = |l: &[String]| {
            toml::Value::Array(l.iter().map(|s| toml::Value::String(s.clone())).collect())
                .to_string()
        };
        format!(
            "\n[resource_packs]\n\
             # The packs chosen on the packs screen, lowest first (\"vanilla\": the game's own,\n\
             # \"file/<name>\": <data dir>/resourcepacks/<name>), and those of them chosen\n\
             # though they were made for another version.\n\
             selected = {}\n\
             incompatible = {}\n",
            list(&self.packs),
            list(&self.incompatible),
        )
    }
}

/// One pack of the stack the resources are made of: its id, its title (for the Resource
/// Packs readout), and its folder or file (none: the game's own pack).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StackEntry {
    pub id: String,
    pub title: String,
    pub path: Option<PathBuf>,
}

/// The player's packs as the resources stack them, lowest first, the game's own among
/// them (a server's go on top of them all).
pub type LocalStack = Arc<[StackEntry]>;

/// The game's own pack alone: written as no stack at all.
pub fn vanilla_stack() -> LocalStack {
    Arc::from(Vec::new())
}

/// Whether a stack is the game's own pack alone.
pub fn is_vanilla(stack: &[StackEntry]) -> bool {
    stack.iter().all(|e| e.id == VANILLA)
}

/// Whether two stacks make the same resources.
pub fn same_stack(a: &[StackEntry], b: &[StackEntry]) -> bool {
    (is_vanilla(a) && is_vanilla(b)) || a == b
}

/// The stack of a repository's selection: its packs lowest first, but a server's.
pub fn stack_of(repository: &Repository) -> LocalStack {
    let entries: Vec<StackEntry> = repository
        .selected_packs()
        .filter(|p| p.source != Source::Server)
        .map(|p| StackEntry {
            id: p.id.clone(),
            title: p.title_text(),
            path: p.path.clone(),
        })
        .collect();
    if is_vanilla(&entries) {
        vanilla_stack()
    } else {
        Arc::from(entries)
    }
}

/// What vanilla reads of a pack's `pack.mcmeta`: its listing, or none if it isn't listed.
fn listing_of(path: &Path, dir: bool) -> Option<ruthenium_assets::pack_meta::Listing> {
    let bytes = if dir {
        read_plain(&path.join("pack.mcmeta"), MAX_MCMETA_BYTES).ok()?
    } else {
        let limits = Limits {
            entry_bytes: MAX_MCMETA_BYTES,
            ..Limits::local()
        };
        Zip::read_one_untrusted(path, "pack.mcmeta", &limits).ok()??
    };
    match read_listing(&bytes) {
        Ok(l) => Some(l),
        Err(e) => {
            eprintln!("[packs] {}: not a pack vanilla lists: {e}", path.display());
            None
        }
    }
}

/// A plain file's bytes (not a link), at most `limit`.
fn read_plain(file: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let m = std::fs::symlink_metadata(file)?;
    if !m.is_file() || m.len() > limit {
        return Err(std::io::Error::other("not a plain file of a size to read"));
    }
    let mut out = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::fs::File::open(file)?, limit + 1),
        &mut out,
    )?;
    if out.len() as u64 > limit {
        return Err(std::io::Error::other("larger than it may be"));
    }
    Ok(out)
}

/// What a path in the packs folder (or one dropped on the screen) is: `PackDetector`
/// (PackDetector.java:21-50) with no links allowed (vanilla's default
/// `allowed_symlinks.txt` is empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detected {
    /// A folder with a `pack.mcmeta`, or a `.zip` file.
    Pack { dir: bool },
    /// A link, or a folder with one inside: vanilla's symlink warning.
    Link,
    /// Neither.
    NotPack,
}

pub fn detect(path: &Path) -> Detected {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return Detected::NotPack;
    };
    if m.file_type().is_symlink() {
        return Detected::Link;
    }
    if m.is_dir() {
        if has_link(path) {
            return Detected::Link;
        }
        let meta = std::fs::symlink_metadata(path.join("pack.mcmeta"));
        if meta.is_ok_and(|m| m.is_file()) {
            Detected::Pack { dir: true }
        } else {
            Detected::NotPack
        }
    } else if m.is_file()
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".zip"))
    {
        Detected::Pack { dir: false }
    } else {
        Detected::NotPack
    }
}

/// Whether a folder has a link anywhere inside (`validateKnownDirectory`); a folder too
/// deep or too large to walk counts as having one.
fn has_link(dir: &Path) -> bool {
    let mut stack = vec![(dir.to_owned(), 0usize)];
    let mut seen = 0usize;
    while let Some((d, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            seen += 1;
            if seen > MAX_WALK || depth > MAX_DEPTH {
                return true;
            }
            match e.file_type() {
                Ok(t) if t.is_symlink() => return true,
                Ok(t) if t.is_dir() => stack.push((e.path(), depth + 1)),
                _ => {}
            }
        }
    }
    false
}

/// The packs of the packs folder (`FolderRepositorySource.loadPacks`), the folder made if
/// it isn't there. Names that aren't Unicode are left out.
pub fn folder_packs(folder: &Path) -> Vec<PackInfo> {
    if let Err(e) = std::fs::create_dir_all(folder) {
        eprintln!("[packs] can't make {}: {e}", folder.display());
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        eprintln!("[packs] can't list {}", folder.display());
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            eprintln!("[packs] {}: not a Unicode name; left out", path.display());
            continue;
        };
        let dir = match detect(&path) {
            Detected::Pack { dir } => dir,
            Detected::Link => {
                eprintln!("[packs] ignoring {}: links aren't allowed", path.display());
                continue;
            }
            Detected::NotPack => continue,
        };
        let Some(listing) = listing_of(&path, dir) else {
            continue;
        };
        out.push(PackInfo {
            id: format!("file/{name}"),
            title: Value::String(name),
            description: listing.description,
            source: Source::Folder,
            compatibility: listing.compatibility,
            config: Config::OPTIONAL,
            path: Some(path),
        });
    }
    out
}

/// The game's built-in packs (`BuiltInPackSource`: the asset index's
/// `minecraft/resourcepacks/*.zip`), read once a run.
pub fn built_in_packs(game: &Path) -> Vec<PackInfo> {
    static READ: Mutex<Option<(PathBuf, Vec<PackInfo>)>> = Mutex::new(None);
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, packs)) = &*read
        && at == game
    {
        return packs.clone();
    }
    let packs = read_built_ins(game);
    *read = Some((game.to_owned(), packs.clone()));
    packs
}

fn read_built_ins(game: &Path) -> Vec<PackInfo> {
    let version = ruthenium_prepare::supported_version();
    let Some(imported) = ruthenium_prepare::import::open(version, game) else {
        return Vec::new();
    };
    let objects = imported.assets.join("objects");
    let Ok(text) = std::fs::read_to_string(imported.asset_index()) else {
        return Vec::new();
    };
    let Ok(index) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, obj) in index
        .get("objects")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let Some(file) = name.strip_prefix("minecraft/resourcepacks/") else {
            continue;
        };
        if file.contains('/') || !file.ends_with(".zip") {
            continue;
        }
        let Some(hash) = obj
            .get("hash")
            .and_then(Value::as_str)
            .filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        let path = objects.join(&hash[..2]).join(hash);
        let Some(listing) = listing_of(&path, false) else {
            continue;
        };
        let id = file.trim_end_matches(".zip").to_owned();
        // `ClientPackSource.SPECIAL_PACK_NAMES` (ClientPackSource.java:32-34).
        let title = match id.as_str() {
            "programmer_art" | "high_contrast" => {
                serde_json::json!({"translate": format!("resourcePack.{id}.name")})
            }
            _ => Value::String(id.clone()),
        };
        out.push(PackInfo {
            id,
            title,
            description: listing.description,
            source: Source::BuiltIn,
            compatibility: listing.compatibility,
            config: Config::OPTIONAL,
            path: Some(path),
        });
    }
    out
}

/// A server's pack as the packs screen lists it (`DownloadedPackSource.loadRequestedPacks`:
/// `server/<serial>/<id>`, "World Specific Resources").
pub fn server_pack(
    serial: usize,
    id: u128,
    description: Value,
    compatibility: Compatibility,
) -> PackInfo {
    PackInfo {
        id: format!("server/{serial:08X}/{}", uuid_text(id)),
        title: serde_json::json!({"translate": "resourcePack.server.name"}),
        description,
        source: Source::Server,
        compatibility,
        config: Config::SERVER,
        path: None,
    }
}

fn uuid_text(id: u128) -> String {
    let h = format!("{id:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Every pack vanilla lists: its own, the built-ins, the server's (`servers`, as the
/// session has them) and the packs folder's.
pub fn discover(folder: &Path, game: Option<&Path>, servers: Vec<PackInfo>) -> Vec<PackInfo> {
    let mut out = vec![PackInfo::vanilla()];
    if let Some(game) = game {
        out.extend(built_in_packs(game));
    }
    out.extend(servers);
    out.extend(folder_packs(folder));
    out
}

/// A pack's icon (`pack.png` at its root), as premultiplied RGBA [`ICON_SIZE`] texels
/// square; none if it has none, or one too large to read (the screen draws its own).
pub fn icon(pack: &PackInfo) -> Option<Vec<u8>> {
    let path = pack.path.as_ref()?;
    let bytes = if std::fs::symlink_metadata(path).ok()?.is_dir() {
        read_plain(&path.join("pack.png"), MAX_ICON_BYTES).ok()?
    } else {
        let limits = Limits {
            entry_bytes: MAX_ICON_BYTES,
            ..Limits::local()
        };
        Zip::read_one_untrusted(path, "pack.png", &limits).ok()??
    };
    let texels = u64::from(MAX_ICON_SIDE).pow(2);
    let img = Image::decode_png_with(&bytes, MAX_ICON_SIDE, texels, &mut |_| true).ok()?;
    Some(scaled_icon(&img))
}

/// `img` stretched to [`ICON_SIZE`] square (as vanilla stretches it to 32 x 32): each
/// texel the mean of the source texels it covers (premultiplied), or the nearest one
/// where the source is smaller.
pub fn scaled_icon(img: &Image) -> Vec<u8> {
    let (w, h) = (img.width.max(1) as usize, img.height.max(1) as usize);
    let n = ICON_SIZE as usize;
    let mut out = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        let (y0, y1) = (y * h / n, ((y + 1) * h).div_ceil(n).max(y * h / n + 1));
        for x in 0..n {
            let (x0, x1) = (x * w / n, ((x + 1) * w).div_ceil(n).max(x * w / n + 1));
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let p = img.pixels.get(sy * w + sx).copied().unwrap_or(0);
                    let a = u64::from(alpha(p));
                    sum[0] += u64::from(red(p)) * a;
                    sum[1] += u64::from(green(p)) * a;
                    sum[2] += u64::from(blue(p)) * a;
                    sum[3] += a;
                    count += 1;
                }
            }
            let count = count.max(1);
            for (i, s) in sum.iter().enumerate() {
                let v = if i == 3 {
                    (s + count / 2) / count
                } else {
                    (s + count * 255 / 2) / (count * 255)
                };
                out.push(v.min(255) as u8);
            }
        }
    }
    out
}

/// vanilla's icon for a pack without one (`PackSelectionScreen.DEFAULT_ICON`).
pub const UNKNOWN_ICON: &str = "assets/minecraft/textures/misc/unknown_pack.png";

/// An icon from the game's client jar (its own pack's `pack.png`, or [`UNKNOWN_ICON`]),
/// as [`icon`] gives one.
pub fn jar_icon(game: &Path, entry: &str) -> Option<Vec<u8>> {
    let version = ruthenium_prepare::supported_version();
    let imported = ruthenium_prepare::import::open(version, game)?;
    let limits = Limits {
        entry_bytes: MAX_ICON_BYTES,
        ..Limits::local()
    };
    let bytes = Zip::read_one_untrusted(&imported.client_jar, entry, &limits).ok()??;
    let texels = u64::from(MAX_ICON_SIDE).pow(2);
    let img = Image::decode_png_with(&bytes, MAX_ICON_SIDE, texels, &mut |_| true).ok()?;
    Some(scaled_icon(&img))
}

/// Copies dropped packs into the folder (`PackSelectionScreen.copyPacks`: each walked,
/// links not followed, nothing over a file already there). Whether every file was copied.
pub fn copy_packs(packs: &[PathBuf], folder: &Path) -> bool {
    let mut ok = true;
    for pack in packs {
        let Some(name) = pack.file_name() else {
            ok = false;
            continue;
        };
        if !copy_tree(pack, &folder.join(name), 0) {
            eprintln!(
                "[packs] couldn't copy all of {} to {}",
                pack.display(),
                folder.display()
            );
            ok = false;
        }
    }
    ok
}

fn copy_tree(from: &Path, to: &Path, depth: usize) -> bool {
    let Ok(m) = std::fs::symlink_metadata(from) else {
        return false;
    };
    if m.is_dir() {
        if depth > MAX_DEPTH || std::fs::create_dir_all(to).is_err() {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(from) else {
            return false;
        };
        let mut ok = true;
        for e in entries.flatten() {
            ok &= copy_tree(&e.path(), &to.join(e.file_name()), depth + 1);
        }
        ok
    } else if m.is_file() {
        // `Files.copy` without REPLACE_EXISTING: a file already there is a failure.
        if std::fs::symlink_metadata(to).is_ok() {
            return false;
        }
        std::fs::copy(from, to).is_ok()
    } else {
        // (A link: vanilla's walk would copy it as one; it never gets here, as a pack
        // with one is refused first.)
        false
    }
}

/// The names of dropped files, as the questions list them (`extractPackNames`).
pub fn names(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| {
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The watch kept on the packs folder while the screen is open (`PackSelectionScreen.Watcher`:
/// the folder and each folder in it): what was last seen there, looked at again now and
/// then. A change asks for the lists to be made again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watch(BTreeSet<(String, u64, Option<SystemTime>)>);

impl Watch {
    /// What is in `folder` and the folders in it now.
    pub fn look(folder: &Path) -> Watch {
        let mut seen = BTreeSet::new();
        let mut add = |dir: &Path, prefix: &str, children: &mut Vec<PathBuf>| {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten().take(MAX_WALK) {
                let Ok(mut m) = e.metadata() else { continue };
                // On Windows an entry's metadata is the listing's copy, and NTFS brings a
                // folder's time there up to date late: ask the folder itself, or it seems
                // to change when nothing did.
                if cfg!(windows) && m.is_dir() {
                    m = std::fs::symlink_metadata(e.path()).unwrap_or(m);
                }
                let name = format!("{prefix}{}", e.file_name().to_string_lossy());
                if m.is_dir() && prefix.is_empty() {
                    children.push(e.path());
                }
                seen.insert((name, m.len(), m.modified().ok()));
            }
        };
        let mut children = Vec::new();
        add(folder, "", &mut children);
        for c in children {
            let prefix = format!("{}/", c.file_name().unwrap_or_default().to_string_lossy());
            add(&c, &prefix, &mut Vec::new());
        }
        Watch(seen)
    }
}

#[cfg(test)]
mod golden;

#[cfg(test)]
mod tests;
