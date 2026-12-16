//! HUD profiles as files: one TOML file each (see [`ruthenium_mods::profile`]) in
//! `config/profiles` under the data folder, named after the profile when it was made.
//! The player's chosen one is in `client.toml`; a profile that lists the server joined
//! is used there instead, until the player leaves or chooses another.
//!
//! A profile deleted is moved into `config/profiles/deleted` (where a file of the same
//! name is replaced), from where it can be put back by hand.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ruthenium_gpu::{Arrival, TextureDesc, TextureId};
use ruthenium_mods::Profile;
use ruthenium_mods::profile::{
    NAME_MAX, file_stem, item_id_clean, servers_from_line, servers_line, text_clean, unique_name,
};
use ruthenium_net::server_list::ServerList;
use ruthenium_render::{MenuItem, Renderer};
use ruthenium_sim::item::{Items, Stack};
use ruthenium_ui::modern::hub::{ProfileAction, ProfileSpec};
use ruthenium_ui::modern::{PickerItem, UiScale};

use super::super::{FormKind, Menu, ProfileField, Screen};
use super::HubView;

/// Whether `s` can be a profile's file name (without `.toml`): letters, digits, `_` and
/// `-`, at most 64 of them.
pub fn profile_stem_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The favicons Ruthenium Options shows for profiles without an item for their icon
/// ([`Menu::want_favicons`]): each made into a texture once, however many profiles show
/// it, and let go when no profile does or the window closes.
#[derive(Debug, Default)]
pub(super) struct Favicons {
    /// Each profile's (PNG), in the slabs' order.
    wanted: Vec<Option<Arc<[u8]>>>,
    /// The textures made of them, by their PNG (none: it is not a favicon).
    made: Vec<(Arc<[u8]>, Option<TextureId>)>,
    /// What the window was given last.
    shown: Option<Vec<Option<u32>>>,
}

impl Favicons {
    /// The profiles want these now (the window is given them again).
    pub fn want(&mut self, wanted: Vec<Option<Vec<u8>>>) {
        self.wanted = wanted.into_iter().map(|w| w.map(Arc::from)).collect();
        self.shown = None;
    }

    /// Makes the textures wanted and lets the others go; the texture index each profile
    /// shows, when that changed since the window was given it.
    pub fn frame(&mut self, renderer: &mut Renderer) -> Option<Vec<Option<u32>>> {
        let wanted = &self.wanted;
        self.made.retain(|(png, texture)| {
            let keep = wanted.iter().flatten().any(|w| w == png);
            if !keep && let Some(t) = texture {
                renderer.destroy_texture(*t);
            }
            keep
        });
        for png in wanted.iter().flatten() {
            if self.made.iter().any(|(p, _)| p == png) {
                continue;
            }
            let Some(rgba) = crate::servers::decode_icon(png) else {
                self.made.push((png.clone(), None));
                continue;
            };
            match renderer.create_texture(TextureDesc::rgba8(64, 64), &[&rgba], Arrival::NextFrame)
            {
                Ok(t) => self.made.push((png.clone(), Some(t))),
                // (Again next frame.)
                Err(e) if e.try_again() => {}
                Err(e) => {
                    eprintln!("[ruthenium] profile favicon upload: {e}");
                    self.made.push((png.clone(), None));
                }
            }
        }
        let shown: Vec<Option<u32>> = wanted
            .iter()
            .map(|w| {
                let w = w.as_ref()?;
                let (_, texture) = self.made.iter().find(|(p, _)| p == w)?;
                texture
                    .filter(|t| renderer.texture_ready(*t))
                    .map(|t| t.index())
            })
            .collect();
        if self.shown.as_ref() == Some(&shown) {
            return None;
        }
        self.shown = Some(shown.clone());
        Some(shown)
    }

    /// Lets every texture go (the window closed).
    pub fn forget(&mut self, renderer: &mut Renderer) {
        for (_, texture) in self.made.drain(..) {
            if let Some(t) = texture {
                renderer.destroy_texture(t);
            }
        }
        self.wanted.clear();
        self.shown = None;
    }
}

/// A profile found in the folder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Listed {
    pub stem: String,
    pub profile: Profile,
}

/// The folder profiles are kept in (none: they are kept nowhere).
#[derive(Debug, Clone, Default)]
pub(super) struct ProfileDir {
    dir: Option<PathBuf>,
}

impl ProfileDir {
    pub fn new(dir: Option<PathBuf>) -> ProfileDir {
        ProfileDir { dir }
    }

    /// Whether profiles are kept in files.
    pub fn kept(&self) -> bool {
        self.dir.is_some()
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The file of the profile `stem`.
    pub fn path(&self, stem: &str) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(format!("{stem}.toml")))
    }

    pub fn exists(&self, stem: &str) -> bool {
        self.path(stem).is_some_and(|p| p.is_file())
    }

    /// The profiles the folder holds that this version reads, by their names (whatever
    /// the case), then their files'. A file that is not one (another version's, or
    /// broken) is not listed.
    pub fn list(&self) -> Vec<Listed> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut listed: Vec<Listed> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let path = e.path();
                if path.extension()? != "toml" || !path.is_file() {
                    return None;
                }
                let stem = path.file_stem()?.to_str()?.to_owned();
                if !profile_stem_ok(&stem) {
                    return None;
                }
                let profile = Profile::parse(&std::fs::read_to_string(&path).ok()?).ok()?;
                Some(Listed { stem, profile })
            })
            .collect();
        sort(&mut listed);
        listed
    }

    /// Reads the profile `stem`.
    pub fn read(&self, stem: &str) -> Result<Profile, String> {
        let path = self.path(stem).ok_or("profiles are not kept")?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Profile::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes `profile` as the profile `stem`.
    pub fn write(&self, stem: &str, profile: &Profile) -> Result<(), String> {
        let path = self.path(stem).ok_or("profiles are not kept")?;
        crate::settings::write_atomically(&path, &profile.to_toml())
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes `profile` as a new file named after it; its file's name.
    pub fn create(&self, profile: &Profile) -> Result<String, String> {
        let dir = self.dir.as_ref().ok_or("profiles are not kept")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let stem = file_stem(&profile.name, |s| {
            dir.join(format!("{s}.toml")).exists()
                || std::fs::read_dir(dir).is_ok_and(|mut d| {
                    // (A file whose name differs only in case is the same one on some
                    // systems.)
                    d.any(|e| {
                        e.ok()
                            .and_then(|e| e.file_name().into_string().ok())
                            .is_some_and(|n| n.eq_ignore_ascii_case(&format!("{s}.toml")))
                    })
                })
        });
        self.write(&stem, profile)?;
        Ok(stem)
    }

    /// Moves the profile `stem`'s file into `deleted`.
    pub fn delete(&self, stem: &str) -> Result<(), String> {
        let (dir, path) = match (&self.dir, self.path(stem)) {
            (Some(d), Some(p)) => (d, p),
            _ => return Err("profiles are not kept".into()),
        };
        let deleted = dir.join("deleted");
        std::fs::create_dir_all(&deleted).map_err(|e| format!("{}: {e}", deleted.display()))?;
        let to = deleted.join(format!("{stem}.toml"));
        std::fs::rename(&path, &to).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The items an icon can be, named in the language they were named in, and a stack of
/// each one drawn.
pub(super) struct ItemList {
    items: Arc<Items>,
    lang: Arc<HashMap<String, String>>,
    pub list: Arc<Vec<PickerItem>>,
    by_name: HashMap<String, i32>,
    names: HashMap<i32, String>,
    stacks: HashMap<i32, Stack>,
}

impl std::fmt::Debug for ItemList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemList")
            .field("items", &self.list.len())
            .finish()
    }
}

impl ItemList {
    fn new(items: Arc<Items>, lang: Arc<HashMap<String, String>>) -> ItemList {
        let mut list = Vec::new();
        let mut by_name = HashMap::new();
        let mut names = HashMap::new();
        for id in 1..items.count() as i32 {
            let c = items.defaults(id);
            let Some((_, key)) = c.name.split_once(':') else {
                continue;
            };
            if c.name == "minecraft:air" {
                continue;
            }
            let stack = items.new_stack(id, 1);
            let name =
                crate::join::plain_text(&ruthenium_sim::item_name::hover_name(&stack), &lang);
            by_name.insert(c.name.to_owned(), id);
            names.insert(id, c.name.to_owned());
            list.push(PickerItem {
                id,
                key: key.to_owned(),
                name,
            });
        }
        ItemList {
            items,
            lang,
            list: Arc::new(list),
            by_name,
            names,
            stacks: HashMap::new(),
        }
    }

    /// An item by its id (`minecraft:stone`).
    fn id_of(&self, name: &str) -> Option<i32> {
        self.by_name.get(name).copied()
    }

    /// An item's id in words (`minecraft:stone`).
    fn name_of(&self, id: i32) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    /// An item's name in words.
    fn words(&self, id: i32) -> Option<&str> {
        self.list
            .binary_search_by_key(&id, |i| i.id)
            .ok()
            .map(|k| self.list[k].name.as_str())
    }

    /// A stack of the item, to draw.
    fn stack(&mut self, id: i32) -> Stack {
        let items = &self.items;
        self.stacks
            .entry(id)
            .or_insert_with(|| items.new_stack(id, 1))
            .clone()
    }
}

/// Profiles by their names (whatever the case), then their files'.
pub(super) fn sort(listed: &mut [Listed]) {
    listed.sort_by(|a, b| {
        let key = |l: &Listed| l.profile.name.to_lowercase();
        key(a).cmp(&key(b)).then_with(|| a.stem.cmp(&b.stem))
    });
}

impl Menu {
    /// Keeps the HUD profiles in `dir`, the one the settings say was chosen in use.
    pub fn set_hud_profiles(&mut self, dir: PathBuf) {
        let m = &mut self.mods;
        m.profiles = ProfileDir::new(Some(dir));
        let mut chosen = self.settings.settings.hud_profile.clone();
        // (A profile chosen whose file has gone: the default one.)
        if !m.profiles.exists(&chosen) && chosen != ruthenium_mods::profile::DEFAULT_STEM {
            chosen = ruthenium_mods::profile::DEFAULT_STEM.into();
        }
        m.stem = chosen.clone();
        m.chosen = chosen.clone();
        m.remember = true;
        m.server_for = None;
        let path = m.profiles.path(&chosen);
        m.load(path);
    }

    /// The profiles there are, the one in use as it is now (it may not be in a file yet).
    fn profiles_listed(&self) -> Vec<Listed> {
        let m = &self.mods;
        let mut listed = m.profiles.list();
        match listed.iter_mut().find(|l| l.stem == m.stem) {
            Some(l) => l.profile = m.profile.clone(),
            None => listed.push(Listed {
                stem: m.stem.clone(),
                profile: m.profile.clone(),
            }),
        }
        sort(&mut listed);
        listed
    }

    /// The profiles as the Profiles tab shows them, and their files' names in the same
    /// order.
    pub(super) fn profile_specs(&self) -> (Vec<ProfileSpec>, Vec<String>) {
        let m = &self.mods;
        let listed = self.profiles_listed();
        let specs = listed
            .iter()
            .map(|l| {
                let icon = l
                    .profile
                    .icon
                    .as_deref()
                    .and_then(|n| m.items.as_ref()?.id_of(n));
                let icon_name = match (icon, &l.profile.icon) {
                    (Some(id), _) => m
                        .items
                        .as_ref()
                        .and_then(|i| i.words(id))
                        .unwrap_or("None")
                        .to_owned(),
                    // (An item this game does not have: its id, as written.)
                    (None, Some(name)) => name.clone(),
                    (None, None) => "None".to_owned(),
                };
                ProfileSpec {
                    name: l.profile.name.clone(),
                    icon,
                    icon_name,
                    favicon: None,
                    servers: servers_line(&l.profile.servers),
                    chosen: l.stem == m.chosen,
                    in_use: l.stem == m.stem,
                    modules_on: l.profile.modules_on(),
                }
            })
            .collect();
        (specs, listed.into_iter().map(|l| l.stem).collect())
    }

    /// The item in the main hand, if there is one.
    pub(super) fn held_item(&self) -> Option<i32> {
        let frame = self.session.as_ref()?.scene().frame()?;
        let h = &frame.hud;
        let selected = usize::try_from(h.selected).unwrap_or(0).min(8);
        let stack = h.slots.get(selected)?;
        (!stack.is_empty()).then(|| stack.item())
    }

    /// The items an icon can be, named, once the game's data is there (again when the
    /// language changes).
    pub(super) fn ensure_items(&mut self) {
        let Some(joiner) = self.joiner.as_mut() else {
            return;
        };
        let Some(data) = joiner.data_if_ready() else {
            return;
        };
        let Some(items) = data.physics.as_ref().map(|p| p.items.clone()) else {
            return;
        };
        let lang = joiner.server_lang();
        let same = self
            .mods
            .items
            .as_ref()
            .is_some_and(|i| Arc::ptr_eq(&i.items, &items) && Arc::ptr_eq(&i.lang, &lang));
        if !same {
            self.mods.items = Some(ItemList::new(items, lang));
        }
    }

    /// Each profile without an item for its icon shows the favicon of (the first of) its
    /// servers that the server list keeps, in the Profiles tab's order.
    pub(super) fn want_favicons(&mut self) {
        let listed = self.profiles_listed();
        let wants = |l: &Listed| l.profile.icon.is_none() && !l.profile.servers.is_empty();
        let loaded;
        let list = match (&self.servers, &self.servers_path) {
            (Some(s), _) => Some(&s.list),
            (None, Some(path)) if listed.iter().any(wants) => {
                loaded = ServerList::load(path);
                Some(&loaded)
            }
            _ => None,
        };
        let wanted = listed
            .iter()
            .map(|l| {
                let list = list.filter(|_| wants(l))?;
                crate::servers::profile_favicon(list, &l.profile.servers)
            })
            .collect();
        self.mods.favicons.want(wanted);
    }

    /// The favicons made for Ruthenium Options while it is open (and let go when it
    /// closes), given to it as they come.
    pub(super) fn profile_favicons_frame(&mut self, renderer: &mut Renderer) {
        let m = &mut self.mods;
        let Some(hub) = &mut m.hub else {
            m.favicons.forget(renderer);
            return;
        };
        if let Some(shown) = m.favicons.frame(renderer) {
            hub.set_favicons(&shown);
        }
    }

    /// Ruthenium Options shows the profiles as they are now (and the modules of the one
    /// in use).
    fn refresh_profiles(&mut self) {
        let (specs, stems) = self.profile_specs();
        self.mods.listed = stems;
        self.want_favicons();
        let held = self.held_item();
        let modules = self.hub_spec().modules;
        if let Some(hub) = &mut self.mods.hub {
            hub.set_profiles(specs, held, &self.fonts);
            hub.set_modules(modules, &self.fonts);
        }
    }

    /// Profile `stem` is the one in use from now on (the one before saved first).
    fn profile_switch(&mut self, stem: &str) {
        if self.mods.stem == stem {
            return;
        }
        let m = &mut self.mods;
        m.editor.cancel(&mut m.profile);
        m.save();
        // (One never changed has no file yet: it would be gone from the list.)
        if m.path.is_some()
            && !m.profiles.exists(&m.stem)
            && let Err(e) = m.profiles.write(&m.stem, &m.profile)
        {
            eprintln!("[ruthenium] could not keep the HUD profile: {e}");
        }
        m.stem = stem.to_owned();
        let path = m.profiles.path(stem);
        // (Nowhere to keep it: a new default profile, in memory.)
        m.load(path);
    }

    /// The player chose profile `stem`: in use from now on, and kept in the settings.
    fn profile_choose(&mut self, stem: &str) {
        self.mods.chosen = stem.to_owned();
        if self.mods.remember && self.settings.settings.hud_profile != stem {
            self.settings.settings.hud_profile = stem.to_owned();
            self.settings.save();
        }
        self.profile_switch(stem);
    }

    /// Every frame: on joining a server one of the profiles lists, that profile is in
    /// use; on leaving it (or joining another), the one the player chose. In between the
    /// player's own choice stands.
    pub(super) fn profile_for_server(&mut self) {
        let has_addr = self.session.is_some() && !self.leaving && !self.server_address.is_empty();
        if self.mods.server_for.as_ref().is_some_and(|known| {
            known.as_deref() == has_addr.then_some(self.server_address.as_str())
        }) {
            return;
        }
        let address = has_addr.then(|| self.server_address.clone());
        self.profile_at(address);
    }

    /// As [`Self::profile_for_server`], joined to `address` (none: to no server).
    fn profile_at(&mut self, address: Option<String>) {
        if self.mods.server_for.as_ref() == Some(&address) {
            return;
        }
        let first = self.mods.server_for.is_none();
        self.mods.server_for = Some(address.clone());
        if first && address.is_none() {
            return;
        }
        let target = address
            .as_deref()
            .and_then(|a| {
                self.profiles_listed()
                    .into_iter()
                    .find(|l| l.profile.used_on(a))
                    .map(|l| l.stem)
            })
            .unwrap_or_else(|| self.mods.chosen.clone());
        if target != self.mods.stem {
            self.profile_switch(&target);
            self.refresh_profiles();
        }
    }

    /// Changes profile `stem` (the one in use, or another's file) with `f`.
    fn profile_edit(&mut self, stem: &str, f: impl FnOnce(&mut Profile)) {
        let m = &mut self.mods;
        if m.stem == stem {
            f(&mut m.profile);
            m.changed = Some(Instant::now());
            m.save();
            return;
        }
        let edited = m.profiles.read(stem).and_then(|mut p| {
            f(&mut p);
            m.profiles.write(stem, &p)
        });
        if let Err(e) = edited {
            eprintln!("[ruthenium] could not change the HUD profile: {e}");
        }
    }

    /// The profile `stem` as it is.
    fn profile_of(&self, stem: &str) -> Option<Profile> {
        if self.mods.stem == stem {
            return Some(self.mods.profile.clone());
        }
        self.mods.profiles.read(stem).ok()
    }

    /// What a profile's slab or page asked for.
    pub(super) fn profile_action(&mut self, action: ProfileAction) {
        let stem_of = |m: &Menu, p: usize| m.mods.listed.get(p).cloned();
        let mut open = None;
        match action {
            ProfileAction::Use(p) => {
                let Some(stem) = stem_of(self, p) else { return };
                self.profile_choose(&stem);
            }
            ProfileAction::New => {
                let listed = self.profiles_listed();
                let mut profile = Profile::default();
                profile.name = unique_name(
                    "New Profile",
                    listed.iter().map(|l| l.profile.name.as_str()),
                );
                match self.mods.profiles.create(&profile) {
                    Ok(stem) => open = Some(stem),
                    Err(e) => eprintln!("[ruthenium] could not make a HUD profile: {e}"),
                }
            }
            ProfileAction::Duplicate(p) => {
                let Some(stem) = stem_of(self, p) else { return };
                let Some(mut copy) = self.profile_of(&stem) else {
                    return;
                };
                let listed = self.profiles_listed();
                copy.name = unique_name(&copy.name, listed.iter().map(|l| l.profile.name.as_str()));
                // (Two profiles for the same server: only the first would be used.)
                copy.servers.clear();
                match self.mods.profiles.create(&copy) {
                    Ok(stem) => open = Some(stem),
                    Err(e) => eprintln!("[ruthenium] could not copy the HUD profile: {e}"),
                }
            }
            ProfileAction::Delete(p) => {
                let Some(stem) = stem_of(self, p) else { return };
                let others: Vec<String> = self
                    .mods
                    .listed
                    .iter()
                    .filter(|s| **s != stem)
                    .cloned()
                    .collect();
                let Some(next) = others.first().cloned() else {
                    return;
                };
                if self.mods.chosen == stem {
                    self.profile_choose(&next);
                } else if self.mods.stem == stem {
                    let chosen = self.mods.chosen.clone();
                    self.profile_switch(&chosen);
                }
                if self.mods.profiles.exists(&stem)
                    && let Err(e) = self.mods.profiles.delete(&stem)
                {
                    eprintln!("[ruthenium] could not delete the HUD profile: {e}");
                }
            }
            ProfileAction::Icon(p, item) => {
                let Some(stem) = stem_of(self, p) else { return };
                let name = item.and_then(|id| {
                    let n = self.mods.items.as_ref()?.name_of(id)?;
                    item_id_clean(n)
                });
                self.profile_edit(&stem, |profile| profile.icon = name);
            }
            ProfileAction::Rename(p) => {
                self.profile_text_open(p, ProfileField::Name);
                return;
            }
            ProfileAction::Servers(p) => {
                self.profile_text_open(p, ProfileField::Servers);
                return;
            }
        }
        // (A new profile's page opens; one deleted, back to the slabs.)
        self.refresh_profiles();
        if let Some(stem) = open
            && let Some(p) = self.mods.listed.iter().position(|s| *s == stem)
            && let Some(hub) = &mut self.mods.hub
        {
            hub.open_profile(Some(p), &self.fonts);
        }
        if matches!(action, ProfileAction::Delete(_))
            && let Some(hub) = &mut self.mods.hub
        {
            hub.open_profile(None, &self.fonts);
        }
    }

    /// Opens the form for profile `p`'s name or servers.
    fn profile_text_open(&mut self, p: usize, field: ProfileField) {
        let Some(scale) = self.scale else { return };
        let Some(stem) = self.mods.listed.get(p).cloned() else {
            return;
        };
        let Some(profile) = self.profile_of(&stem) else {
            return;
        };
        let over_world = self.mods.hub_over_world;
        let (label, value, max, hint, message) = match field {
            ProfileField::Name => (
                "Name",
                profile.name.clone(),
                NAME_MAX,
                profile.name.clone(),
                "What the profile's slab says",
            ),
            ProfileField::Servers => (
                "Servers",
                servers_line(&profile.servers),
                1024,
                "play.example.org, *.example.net".to_owned(),
                "Joining one of these servers puts this profile in use. Separate them \
                 with commas; *.example.org takes in example.org and every name under it.",
            ),
        };
        self.hub_keep_query();
        self.hub_gone();
        let spec = ruthenium_ui::modern::FormSpec {
            title: profile.name.clone(),
            message: vec![message.into()],
            centre: Default::default(),
            code: None,
            fields: vec![ruthenium_ui::modern::Field {
                label: label.into(),
                value,
                max,
                hint,
            }],
            buttons: vec![
                super::super::button("Done", ruthenium_ui::modern::Action::Confirm),
                super::super::button("Cancel", ruthenium_ui::modern::Action::Cancel),
            ],
        };
        let form = ruthenium_ui::modern::FormScreen::new(scale, &self.fonts, spec);
        self.transition.change_screen();
        self.screen = Screen::Form(
            FormKind::ProfileText {
                profile: p,
                field,
                over_world,
            },
            Box::new(form),
            ruthenium_net::server_list::PackStatus::Prompt,
        );
    }

    /// The form for a profile's name or servers closed, with them (`Some`) when Done was
    /// pressed: an empty name keeps the old one. Ruthenium Options comes back on the
    /// profile's page.
    pub(in super::super) fn profile_text_done(
        &mut self,
        p: usize,
        field: ProfileField,
        over_world: bool,
        text: Option<String>,
    ) {
        let stem = self.mods.listed.get(p).cloned();
        if let (Some(stem), Some(text)) = (&stem, text) {
            match field {
                ProfileField::Name => {
                    if let Some(name) = text_clean(&text, NAME_MAX) {
                        self.profile_edit(stem, |profile| profile.name = name);
                    }
                }
                ProfileField::Servers => {
                    let servers = servers_from_line(&text);
                    self.profile_edit(stem, |profile| profile.servers = servers);
                }
            }
            // (Joined to one of them now: it is used here.)
            let at = self.mods.server_for.take().flatten();
            self.mods.server_for = Some(None);
            self.profile_at(at);
        }
        let Some(scale) = self.scale else { return };
        self.open_hub(scale, HubView::Profiles);
        self.mods.hub_over_world = over_world;
        self.hub_restore_query();
        // (Renamed, it may stand elsewhere among the others.)
        let at = stem.and_then(|s| self.mods.listed.iter().position(|l| *l == s));
        if let (Some(p), Some(hub)) = (at, &mut self.mods.hub) {
            hub.open_profile(Some(p), &self.fonts);
        }
    }

    /// Hands the renderer the items Ruthenium Options shows (none away from it), in
    /// pixels.
    pub(in super::super) fn hub_icons(&mut self, renderer: &mut Renderer) {
        let icons = match (&self.screen, &self.mods.hub, self.scale) {
            (Screen::Hub, Some(hub), Some(scale)) if self.transition.menu_still() => {
                hub.icons().into_iter().map(|i| (i, scale)).collect()
            }
            _ => Vec::new(),
        };
        if icons.is_empty() && !self.mods.icons_sent {
            return;
        }
        let Some(list) = self.mods.items.as_mut() else {
            return;
        };
        let items: Vec<MenuItem> = icons
            .into_iter()
            .map(|(icon, scale): (_, UiScale)| {
                let px = scale.px;
                let c = icon.clip;
                MenuItem {
                    stack: list.stack(icon.item),
                    x: icon.rect.x * px,
                    y: icon.rect.y * px,
                    size: icon.rect.w * px,
                    clip: [
                        (c.x * px).floor() as i32,
                        (c.y * px).floor() as i32,
                        ((c.x + c.w) * px).ceil() as i32,
                        ((c.y + c.h) * px).ceil() as i32,
                    ],
                }
            })
            .collect();
        self.mods.icons_sent = !items.is_empty();
        renderer.set_menu_items(items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_made_listed_read_and_moved_away_in_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = ProfileDir::new(Some(tmp.path().join("profiles")));
        assert!(dir.list().is_empty());
        let mut pvp = Profile::default();
        pvp.name = "PvP".into();
        pvp.state_mut(0).enabled = true;
        assert_eq!(dir.create(&pvp).as_deref(), Ok("pvp"));
        // The same name again: a file of its own.
        assert_eq!(dir.create(&pvp).as_deref(), Ok("pvp_2"));
        let mut build = Profile::default();
        build.name = "building".into();
        assert_eq!(dir.create(&build).as_deref(), Ok("building"));
        // What is no profile of this version is not listed.
        std::fs::write(dir.path("newer").unwrap(), "schema = 99\n").unwrap();
        std::fs::write(dir.path("broken").unwrap(), "[hud\n").unwrap();
        std::fs::write(tmp.path().join("profiles/notes.txt"), "x").unwrap();
        let listed = dir.list();
        let stems: Vec<&str> = listed.iter().map(|l| l.stem.as_str()).collect();
        assert_eq!(stems, ["building", "pvp", "pvp_2"]);
        assert_eq!(listed[1].profile, pvp);
        assert_eq!(dir.read("pvp"), Ok(pvp.clone()));
        assert!(dir.read("newer").is_err());
        dir.delete("pvp").unwrap();
        assert!(!dir.exists("pvp"));
        let moved = tmp.path().join("profiles/deleted/pvp.toml");
        assert_eq!(
            Profile::parse(&std::fs::read_to_string(moved).unwrap()),
            Ok(pvp)
        );
        assert_eq!(dir.list().len(), 2);
        // Kept nowhere: nothing to list, make or move.
        let none = ProfileDir::new(None);
        assert!(
            none.list().is_empty() && none.create(&build).is_err() && none.delete("x").is_err()
        );
        assert!(profile_stem_ok("pvp_2-a") && !profile_stem_ok("../x") && !profile_stem_ok(""));
    }

    fn menu_in(dir: &Path) -> Menu {
        let mut m = Menu::new(
            None,
            crate::menu::Accounts::disabled(),
            crate::settings::SettingsFile::transient(),
        );
        m.layout((1280, 720));
        m.screen = Screen::Game;
        m.set_hud_profiles(dir.to_path_buf());
        m
    }

    fn place(m: &Menu, stem: &str) -> usize {
        let at = m.mods.listed.iter().position(|s| s == stem);
        at.unwrap_or_else(|| panic!("{stem} not in {:?}", m.mods.listed))
    }

    #[test]
    fn profiles_are_made_chosen_named_copied_and_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("profiles");
        let mut m = menu_in(&dir);
        let Some(scale) = m.scale else { panic!() };
        m.open_hub(scale, HubView::Profiles);
        assert_eq!(m.mods.listed, ["default"]);
        m.mods.profile.state_mut(0).enabled = true;
        // A new one is made in its file and its page opens; the one in use stays.
        m.profile_action(ProfileAction::New);
        assert!(dir.join("new_profile.toml").exists());
        assert_eq!(m.mods.listed, ["default", "new_profile"]);
        assert_eq!(m.mods.stem, "default");
        // Used, it is chosen and kept in the settings, and the one before is saved.
        m.profile_action(ProfileAction::Use(1));
        assert_eq!(
            (m.mods.stem.as_str(), m.mods.chosen.as_str()),
            ("new_profile", "new_profile")
        );
        assert_eq!(m.settings.settings.hud_profile, "new_profile");
        assert!(!m.mods.profile.state(0).enabled);
        let default = ProfileDir::new(Some(dir.clone())).read("default").unwrap();
        assert!(default.state(0).enabled);
        // Renamed by its form: its file stays, it moves among the others.
        m.profile_action(ProfileAction::Rename(1));
        assert!(matches!(
            m.screen,
            Screen::Form(
                FormKind::ProfileText {
                    profile: 1,
                    field: ProfileField::Name,
                    ..
                },
                ..
            )
        ));
        m.profile_text_done(1, ProfileField::Name, false, Some("  Bed Wars ".into()));
        assert_eq!(m.mods.profile.name, "Bed Wars");
        assert_eq!(m.mods.listed, ["new_profile", "default"]);
        assert!(matches!(m.screen, Screen::Hub));
        // An empty name changes nothing; Cancel neither.
        m.profile_text_done(0, ProfileField::Name, false, Some("   ".into()));
        m.profile_text_done(0, ProfileField::Name, false, None);
        assert_eq!(m.mods.profile.name, "Bed Wars");
        // One not in use is changed in its file.
        let p = place(&m, "default");
        m.profile_text_done(
            p,
            ProfileField::Servers,
            false,
            Some("a.org; *.B.net".into()),
        );
        let default = ProfileDir::new(Some(dir.clone())).read("default").unwrap();
        assert_eq!(default.servers, ["a.org", "*.B.net"]);
        m.profile_action(ProfileAction::Icon(p, None));
        // A copy has its own name and no servers.
        m.profile_action(ProfileAction::Duplicate(place(&m, "default")));
        let copy = ProfileDir::new(Some(dir.clone()))
            .read("default_2")
            .unwrap();
        assert_eq!(copy.name, "Default 2");
        assert!(copy.servers.is_empty() && copy.state(0).enabled);
        // Deleting the chosen one chooses another; its file goes aside.
        let p = place(&m, "new_profile");
        m.profile_action(ProfileAction::Delete(p));
        assert!(!dir.join("new_profile.toml").exists());
        assert!(dir.join("deleted").join("new_profile.toml").exists());
        assert_eq!(m.mods.stem, m.mods.chosen);
        assert_ne!(m.mods.stem, "new_profile");
        assert_eq!(m.settings.settings.hud_profile, m.mods.chosen);
        // The last one is never deleted.
        m.profile_action(ProfileAction::Delete(0));
        m.profile_action(ProfileAction::Delete(0));
        assert_eq!(m.mods.listed.len(), 1);
    }

    #[test]
    fn a_servers_profile_is_used_there_and_the_chosen_one_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("profiles");
        let store = ProfileDir::new(Some(dir.clone()));
        let mut pvp = Profile::default();
        pvp.name = "PvP".into();
        pvp.servers = vec!["*.example.org".into()];
        pvp.state_mut(0).enabled = true;
        store.create(&pvp).unwrap();
        let mut m = menu_in(&dir);
        m.mods.listed = m.profile_specs().1;
        m.profile_at(None);
        assert_eq!(m.mods.stem, "default");
        m.profile_at(Some("play.Example.org:25565".into()));
        assert_eq!(
            (m.mods.stem.as_str(), m.mods.chosen.as_str()),
            ("pvp", "default")
        );
        assert!(m.mods.profile.state(0).enabled);
        // Chosen by hand there, the player's choice stands until the server changes.
        m.profile_action(ProfileAction::Use(place(&m, "default")));
        m.profile_at(Some("play.Example.org:25565".into()));
        assert_eq!(m.mods.stem, "default");
        m.profile_at(Some("other.net".into()));
        assert_eq!(m.mods.stem, "default");
        m.profile_at(Some("example.org".into()));
        assert_eq!(m.mods.stem, "pvp");
        // Away from it: the chosen one, and the settings never named the server's.
        m.profile_at(None);
        assert_eq!(m.mods.stem, "default");
        assert_eq!(m.settings.settings.hud_profile, "default");
    }
}
