//! A HUD profile: every module's state (shown or not, where, its settings), and the TOML
//! file it is kept in.
//!
//! ```toml
//! schema = 2
//!
//! [profile]
//! name = "PvP"
//! icon = "minecraft:diamond_sword"
//! servers = ["play.example.org", "*.example.net"]
//!
//! [hud.fps]
//! enabled = true
//! place = { anchor = "top_left", offset = [4.0, 4.0], scale = 1.0 }
//! background = true
//! ```
//!
//! Reading takes what it understands and keeps the rest: keys it does not know (a newer
//! version's settings and modules, a hand's notes) are written back as they were. A value
//! out of its range takes its default. A file whose `schema` is newer than this version's
//! is not read at all, so that it is not written over with less; one without a `schema`
//! is read as this version's.
//!
//! Schema 1 had every module off from the start, and the game's own parts (the chat, the
//! boss bars, the player list) showed as the game draws them while their modules were
//! off. Since schema 2 those modules are on from the start and off hides the part: a
//! schema-1 file's module that was off is read as on, where it starts and with its
//! settings as they start (what showed then), and a Boss Bar that was on with its old
//! Hide setting as off.
//!
//! A profile's `icon` is an item's id, which its slab shows; `servers` are the addresses
//! (see [`server_matches`]) on which it is used of itself.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::module::{HudModule, Kind, MODULES, SettingDef};
use crate::place::{Anchor, Placement, clamp_scale};

static NEXT_PROFILE_REV: AtomicU64 = AtomicU64::new(1);

fn next_profile_rev() -> u64 {
    NEXT_PROFILE_REV.fetch_add(1, Ordering::Relaxed)
}

/// The file's layout version; a change that old versions would misread raises it.
pub const SCHEMA: i64 = 2;

/// The profile every installation starts with: its name, and its file's.
pub const DEFAULT_NAME: &str = "Default";
pub const DEFAULT_STEM: &str = "default";

/// The longest a profile's name is, in characters.
pub const NAME_MAX: usize = 32;
/// How many servers a profile lists at most, and the longest a server's address is.
pub const SERVERS_MAX: usize = 32;
const SERVER_MAX: usize = 255;
/// The port a server's address means when it names none.
const DEFAULT_PORT: u16 = 25565;

/// The furthest from its anchor a file can put a module, in GUI units.
const MAX_OFFSET: f32 = 16_384.0;

/// Why a profile file was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// It is not TOML: what is wrong with it.
    Syntax(String),
    /// A newer Ruthenium wrote it, at this schema: it is not to be written over.
    Newer(i64),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Syntax(e) => f.write_str(e),
            ParseError::Newer(n) => write!(
                f,
                "it is of schema {n}, which a newer Ruthenium wrote (this one reads up to {SCHEMA})"
            ),
        }
    }
}

/// One module's state.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleState {
    /// The player has it on.
    pub enabled: bool,
    pub placement: Placement,
    /// A value for each of the module's settings.
    pub values: Vec<usize>,
    /// The words of each of its settings that are words ([`Kind::Text`]), and nothing
    /// for the others.
    pub texts: Vec<String>,
}

impl ModuleState {
    /// How `module` starts.
    fn default_of(module: &dyn HudModule) -> ModuleState {
        ModuleState {
            enabled: module.default_enabled(),
            placement: module.default_placement(),
            values: module.settings().iter().map(|s| s.default).collect(),
            texts: module.settings().iter().map(text_default).collect(),
        }
    }

    /// The words of setting `i`, if it is words ([`Kind::Text`]); else nothing.
    pub fn text(&self, i: usize) -> &str {
        self.texts.get(i).map_or("", String::as_str)
    }
}

/// What a setting's words start as: nothing, for one that is not words.
fn text_default(def: &SettingDef) -> String {
    match def.kind {
        Kind::Text { default, .. } => default.to_owned(),
        _ => String::new(),
    }
}

/// Words for a [`Kind::Text`] setting as it keeps them: without control characters
/// and the section sign (as the game's edit box takes typed text, `StringUtil.filterText`),
/// at most `max` characters, without spaces at either end; `None` when nothing is left.
pub fn text_clean(text: &str, max: usize) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|&c| c != '\u{a7}' && !c.is_control())
        .take(max)
        .collect();
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_owned())
}

/// See the module docs.
#[derive(Debug)]
pub struct Profile {
    pub name: String,
    /// The item its slab shows (`minecraft:diamond_sword`), if one was chosen.
    pub icon: Option<String>,
    /// The servers it is used on of itself, as the player wrote them (see
    /// [`server_matches`]).
    pub servers: Vec<String>,
    /// By the modules' places in [`MODULES`].
    states: Vec<ModuleState>,
    /// What each module's table held besides.
    unknown: Vec<toml::Table>,
    /// What the file held besides: its own keys, without `schema`, `profile.name` and
    /// the modules there are.
    rest: toml::Table,
    /// Monotonic revision bumped on every mutation or construction/clone for O(1) cache
    /// invalidation (excluded from `PartialEq`).
    revision: u64,
}

impl Clone for Profile {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            icon: self.icon.clone(),
            servers: self.servers.clone(),
            states: self.states.clone(),
            unknown: self.unknown.clone(),
            rest: self.rest.clone(),
            revision: next_profile_rev(),
        }
    }
}

impl PartialEq for Profile {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.icon == other.icon
            && self.servers == other.servers
            && self.states == other.states
            && self.unknown == other.unknown
            && self.rest == other.rest
    }
}

impl Default for Profile {
    /// Every module as it starts: on or off ([`HudModule::default_enabled`]), where it
    /// stands by default, with its default settings.
    fn default() -> Profile {
        Profile {
            name: DEFAULT_NAME.into(),
            icon: None,
            servers: Vec::new(),
            states: MODULES
                .iter()
                .map(|m| ModuleState::default_of(*m))
                .collect(),
            unknown: vec![toml::Table::new(); MODULES.len()],
            rest: toml::Table::new(),
            revision: next_profile_rev(),
        }
    }
}

fn number(v: &toml::Value) -> Option<f32> {
    match v {
        toml::Value::Float(f) => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

/// A placement from a file's `place`: what is missing or unusable as in `default`.
fn read_placement(v: Option<&toml::Value>, default: Placement) -> Placement {
    let Some(t) = v.and_then(toml::Value::as_table) else {
        return default;
    };
    let anchor = t
        .get("anchor")
        .and_then(toml::Value::as_str)
        .and_then(Anchor::parse);
    let offset = t
        .get("offset")
        .and_then(toml::Value::as_array)
        .filter(|a| a.len() == 2)
        .and_then(|a| Some([number(&a[0])?, number(&a[1])?]))
        .map(|o| o.map(|v| v.clamp(-MAX_OFFSET, MAX_OFFSET)));
    // An offset is from its own anchor: one without the other says nothing.
    let (anchor, offset) = match (anchor, offset) {
        (Some(a), Some(o)) => (a, o),
        _ => (default.anchor, default.offset),
    };
    Placement {
        anchor,
        offset,
        scale: t
            .get("scale")
            .and_then(number)
            .map_or(default.scale, clamp_scale),
    }
}

/// A setting's value from a file's.
fn read_value(def: &SettingDef, v: &toml::Value) -> Option<usize> {
    match def.kind {
        Kind::Switch => v.as_bool().map(usize::from),
        // (Or `true` and `false`, as one that was a switch was written.)
        Kind::Choice(options) => {
            let key = match v {
                toml::Value::Boolean(true) => "on",
                toml::Value::Boolean(false) => "off",
                v => v.as_str()?,
            };
            options.iter().position(|o| o.0 == key)
        }
        Kind::Slider { min, max, step, .. } => {
            let n = i32::try_from(v.as_integer()?).ok()?;
            let step = step.max(1);
            (min..=max)
                .contains(&n)
                .then(|| ((n - min) / step) as usize)
        }
        // (Or a preset's name, as Text Colour's choices were written.)
        Kind::Colour => {
            let s = v.as_str()?;
            crate::colour::parse(s)
                .or_else(|| crate::colour::named(s))
                .map(|c| c as usize)
        }
        // (The words are read with [`read_text`].)
        Kind::Text { .. } => None,
    }
}

/// A [`Kind::Text`] setting's words from a file's value.
fn read_text(def: &SettingDef, v: &toml::Value) -> Option<String> {
    match def.kind {
        Kind::Text { max, .. } => text_clean(v.as_str()?, max),
        _ => None,
    }
}

/// A setting's value as a file has it.
fn write_value(def: &SettingDef, value: usize) -> String {
    match def.kind {
        Kind::Switch => (value != 0).to_string(),
        Kind::Choice(options) => {
            let key = options.get(value).or(options.first()).map_or("", |o| o.0);
            toml::Value::String(key.into()).to_string()
        }
        Kind::Slider { min, step, .. } => (min + value as i32 * step.max(1)).to_string(),
        Kind::Colour => toml::Value::String(crate::colour::format(value as u32)).to_string(),
        // (Written by [`Profile::to_toml`] from the words.)
        Kind::Text { .. } => String::new(),
    }
}

/// A key as TOML takes it: bare where it can be.
fn key(k: &str) -> String {
    let bare = !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        k.to_owned()
    } else {
        toml::Value::String(k.into()).to_string()
    }
}

/// A table's entries as lines; tables in it are written in one line each.
fn lines(table: &toml::Table, out: &mut String) {
    for (k, v) in table {
        out.push_str(&format!("{} = {v}\n", key(k)));
    }
}

impl Profile {
    /// Reads a profile file; see the module docs.
    pub fn parse(text: &str) -> Result<Profile, ParseError> {
        let mut rest: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ParseError::Syntax(e.to_string()))?;
        let schema = match rest.remove("schema") {
            Some(toml::Value::Integer(n)) if n > SCHEMA => {
                return Err(ParseError::Newer(n));
            }
            Some(toml::Value::Integer(n)) => n,
            _ => SCHEMA,
        };
        // (Something else where these tables belong says nothing, and could not be
        // written back beside them.)
        for table in ["profile", "hud"] {
            if rest.get(table).is_some_and(|v| !v.is_table()) {
                rest.remove(table);
            }
        }
        let mut profile = Profile::default();
        if let Some(toml::Value::Table(p)) = rest.get_mut("profile") {
            match p.remove("name") {
                // (Before profiles had names of their own, every file was "default".)
                Some(toml::Value::String(name)) if name == DEFAULT_STEM => {}
                Some(toml::Value::String(name)) => {
                    if let Some(name) = text_clean(&name, NAME_MAX) {
                        profile.name = name;
                    }
                }
                _ => {}
            }
            match p.remove("icon") {
                Some(toml::Value::String(icon)) => profile.icon = item_id_clean(&icon),
                Some(other) => {
                    p.insert("icon".into(), other);
                }
                None => {}
            }
            match p.remove("servers") {
                Some(toml::Value::Array(listed)) => {
                    profile.servers = servers_clean(listed.iter().filter_map(toml::Value::as_str));
                }
                Some(other) => {
                    p.insert("servers".into(), other);
                }
                None => {}
            }
            if p.is_empty() {
                rest.remove("profile");
            }
        }
        if let Some(toml::Value::Table(hud)) = rest.get_mut("hud") {
            for (i, module) in MODULES.iter().enumerate() {
                let Some(toml::Value::Table(mut t)) = hud.remove(module.id()) else {
                    continue;
                };
                let state = &mut profile.states[i];
                let on = t.get("enabled").and_then(toml::Value::as_bool);
                // (Schema 1: off was the game's own part, as the game draws it.)
                let as_it_starts = schema < 2 && module.default_enabled() && on == Some(false);
                if let Some(on) = on {
                    state.enabled = on;
                }
                state.placement = read_placement(t.get("place"), state.placement);
                t.remove("enabled");
                t.remove("place");
                for (def, (value, text)) in module
                    .settings()
                    .iter()
                    .zip(state.values.iter_mut().zip(&mut state.texts))
                {
                    let Some(v) = t.remove(def.key) else {
                        continue;
                    };
                    if let Kind::Text { .. } = def.kind {
                        if let Some(v) = read_text(def, &v) {
                            *text = v;
                        }
                    } else if let Some(v) = read_value(def, &v) {
                        *value = v;
                    }
                }
                if schema < 2 && module.id() == "boss_bar" {
                    // (Schema 1's Hide: no bars while the module was on.)
                    let hide = t.remove("hide").and_then(|v| v.as_bool());
                    if hide == Some(true) && state.enabled {
                        state.enabled = false;
                    }
                }
                if as_it_starts {
                    *state = ModuleState::default_of(*module);
                }
                profile.unknown[i] = t;
            }
            if hud.is_empty() {
                rest.remove("hud");
            }
        }
        profile.rest = rest;
        Ok(profile)
    }

    /// The profile as its file; see the module docs.
    pub fn to_toml(&self) -> String {
        let mut s = String::from(
            "# A Ruthenium HUD profile: which modules show, where, and how.\n\
             # Ruthenium Options and the HUD editor write it (Right Shift in a world); it can\n\
             # be edited by hand\n\
             # while Ruthenium is not running.\n",
        );
        s.push_str(&format!("schema = {SCHEMA}\n"));
        // What is not a table has to come before the first one.
        for (k, v) in self.rest.iter().filter(|(_, v)| !v.is_table()) {
            s.push_str(&format!("{} = {v}\n", key(k)));
        }
        s.push_str(&format!(
            "\n[profile]\nname = {}\n",
            toml::Value::String(self.name.clone())
        ));
        if let Some(icon) = &self.icon {
            s.push_str(&format!("icon = {}\n", toml::Value::String(icon.clone())));
        }
        let servers: Vec<String> = self
            .servers
            .iter()
            .map(|a| toml::Value::String(a.clone()).to_string())
            .collect();
        s.push_str(&format!(
            "# Used of itself on joining one of these (\"*.example.org\": it and its subdomains).\n\
             servers = [{}]\n",
            servers.join(", ")
        ));
        if let Some(toml::Value::Table(p)) = self.rest.get("profile") {
            lines(p, &mut s);
        }
        for (i, module) in MODULES.iter().enumerate() {
            let state = &self.states[i];
            let p = &state.placement;
            s.push_str(&format!(
                "\n# {}: {}.\n[hud.{}]\nenabled = {}\n\
                 place = {{ anchor = \"{}\", offset = [{:?}, {:?}], scale = {:?} }}\n",
                module.name(),
                module.about(),
                module.id(),
                state.enabled,
                p.anchor.key(),
                p.offset[0],
                p.offset[1],
                p.scale,
            ));
            for (i, (def, &value)) in module.settings().iter().zip(&state.values).enumerate() {
                let value = match def.kind {
                    Kind::Text { .. } => toml::Value::String(state.text(i).to_owned()).to_string(),
                    _ => write_value(def, value),
                };
                s.push_str(&format!("{} = {value}\n", def.key));
            }
            lines(&self.unknown[i], &mut s);
        }
        // Modules this version does not have; and what is no module at all, kept as it
        // was all the same.
        if let Some(toml::Value::Table(hud)) = self.rest.get("hud") {
            for (id, v) in hud {
                if let toml::Value::Table(t) = v {
                    s.push_str(&format!("\n[hud.{}]\n", key(id)));
                    lines(t, &mut s);
                }
            }
            if hud.values().any(|v| !v.is_table()) {
                s.push_str("\n[hud]\n");
                for (id, v) in hud.iter().filter(|(_, v)| !v.is_table()) {
                    s.push_str(&format!("{} = {v}\n", key(id)));
                }
            }
        }
        for (k, v) in &self.rest {
            if let (toml::Value::Table(t), false) = (v, ["profile", "hud"].contains(&k.as_str())) {
                s.push_str(&format!("\n[{}]\n", key(k)));
                lines(t, &mut s);
            }
        }
        s
    }

    /// Monotonic revision bumped whenever this profile is created, cloned, or mutated.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether any non-default custom HUD module is enabled in this profile.
    pub fn any_custom_hud_enabled(&self) -> bool {
        MODULES
            .iter()
            .enumerate()
            .any(|(i, m)| m.on_hud() && !m.default_enabled() && self.states[i].enabled)
    }

    /// The state of the module at this place in [`MODULES`].
    pub fn state(&self, module: usize) -> &ModuleState {
        &self.states[module]
    }

    pub fn state_mut(&mut self, module: usize) -> &mut ModuleState {
        self.revision = next_profile_rev();
        &mut self.states[module]
    }

    /// A module back where it stands by default, at its own size.
    pub fn reset_placement(&mut self, module: usize) {
        self.revision = next_profile_rev();
        self.states[module].placement = MODULES[module].default_placement();
    }

    /// Every setting of a module back to its default (whether it is on and where it
    /// stands are kept); whether anything changed.
    pub fn reset_settings(&mut self, module: usize) -> bool {
        let fresh = ModuleState::default_of(MODULES[module]);
        let state = &mut self.states[module];
        let changed = state.values != fresh.values || state.texts != fresh.texts;
        state.values = fresh.values;
        state.texts = fresh.texts;
        if changed {
            self.revision = next_profile_rev();
        }
        changed
    }

    /// How many modules it has on.
    pub fn modules_on(&self) -> usize {
        self.states.iter().filter(|s| s.enabled).count()
    }

    /// Whether it is used of itself on the server at `address`.
    pub fn used_on(&self, address: &str) -> bool {
        self.servers.iter().any(|p| server_matches(p, address))
    }
}

/// An item's id as a profile keeps it for its icon: `namespace:path` in lower case
/// (`minecraft:` when none is written); `None` for what is no id.
pub fn item_id_clean(id: &str) -> Option<String> {
    let id = id.trim().to_ascii_lowercase();
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", &id));
    let ok = |s: &str, extra: &[char]| {
        !s.is_empty()
            && s.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || "_-.".contains(c)
                    || extra.contains(&c)
            })
    };
    (ok(namespace, &[]) && ok(path, &['/']) && id.len() <= 128)
        .then(|| format!("{namespace}:{path}"))
}

/// A server's address split for matching: its host in lower case without a final dot,
/// and its port (`None`: none written). An IPv6 host is in brackets, as typed.
fn host_port(address: &str) -> (String, Option<u16>) {
    let a = address.trim().to_ascii_lowercase();
    let (host, port) = match a.rsplit_once(':') {
        // (`::1` without brackets is all host.)
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => match p.parse::<u16>() {
            Ok(p) => (h.to_owned(), Some(p)),
            Err(_) => (a.clone(), None),
        },
        _ => (a.clone(), None),
    };
    (host.trim_end_matches('.').to_owned(), port)
}

/// Whether `pattern`, a server a profile lists, takes in the server at `address` (as the
/// player typed it in the server list). Case and a final dot do not count; an address
/// without a port is on 25565. A pattern without a port takes any port; one that starts
/// with `*.` takes in its domain and every name under it (`*.example.org`: example.org
/// and play.example.org).
pub fn server_matches(pattern: &str, address: &str) -> bool {
    let (host, port) = host_port(address);
    let (want, want_port) = host_port(pattern);
    if host.is_empty() || want.is_empty() {
        return false;
    }
    if want_port.is_some_and(|p| p != port.unwrap_or(DEFAULT_PORT)) {
        return false;
    }
    match want.strip_prefix("*.") {
        Some(domain) if !domain.is_empty() => {
            host == domain || host.strip_suffix(domain).is_some_and(|h| h.ends_with('.'))
        }
        _ => host == want,
    }
}

/// Servers as a profile keeps them: without spaces, at most [`SERVERS_MAX`], each once
/// (whatever its case), none empty or over 255 characters.
pub fn servers_clean<'a>(listed: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for s in listed {
        let s: String = s
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .collect();
        if s.is_empty() || s.len() > SERVER_MAX {
            continue;
        }
        if kept.iter().any(|k| k.eq_ignore_ascii_case(&s)) {
            continue;
        }
        kept.push(s);
        if kept.len() == SERVERS_MAX {
            break;
        }
    }
    kept
}

/// Servers as the player types them in one line: split at commas, semicolons and spaces.
pub fn servers_from_line(line: &str) -> Vec<String> {
    servers_clean(line.split([',', ';', ' ']))
}

/// The servers in one line, as [`servers_from_line`] reads them back.
pub fn servers_line(servers: &[String]) -> String {
    servers.join(", ")
}

/// A file's name (without `.toml`) for a profile called `name`: its letters and digits
/// in lower case, other runs as one `_`, at most 32 characters; "profile" when nothing
/// is left; with `_2`, `_3`... after it while `taken` says the name is in use. Never a
/// name Windows keeps for itself.
pub fn file_stem(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut stem = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if stem.len() >= 32 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            stem.push(c);
        } else if !stem.is_empty() && !stem.ends_with('_') {
            stem.push('_');
        }
    }
    let mut stem = stem.trim_end_matches('_').to_owned();
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if stem.is_empty() {
        stem = "profile".into();
    } else if RESERVED.contains(&stem.as_str()) {
        stem = format!("{stem}_profile");
    }
    let mut candidate = stem.clone();
    let mut n = 2;
    while taken(&candidate) {
        candidate = format!("{stem}_{n}");
        n += 1;
    }
    candidate
}

/// A name for a profile that is none of `names` (whatever the case): `base`, else
/// `base 2`, `base 3`..., at most [`NAME_MAX`] characters.
pub fn unique_name<'a>(base: &str, names: impl Iterator<Item = &'a str> + Clone) -> String {
    let free = |n: &str| !names.clone().any(|m| m.eq_ignore_ascii_case(n));
    let base: String = base.chars().take(NAME_MAX).collect();
    if free(&base) {
        return base;
    }
    (2..)
        .map(|k| {
            let tail = format!(" {k}");
            let room = NAME_MAX.saturating_sub(tail.chars().count());
            let head: String = base.chars().take(room).collect();
            format!("{}{tail}", head.trim_end())
        })
        .find(|n| free(n))
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::by_id;

    #[test]
    fn reset_settings_keeps_whether_a_module_is_on_and_where_it_stands() {
        let mut p = Profile::default();
        let nick = by_id("nick_hider").unwrap();
        let fresh = p.state(nick).clone();
        let s = p.state_mut(nick);
        s.enabled = !fresh.enabled;
        s.placement = Placement::new(Anchor::Centre, 3.0, 4.0);
        s.values.iter_mut().for_each(|v| *v = 1);
        s.texts[0] = "Someone".into();
        let (enabled, placement) = (s.enabled, s.placement);
        assert!(p.reset_settings(nick));
        let s = p.state(nick);
        assert_eq!((&s.values, &s.texts), (&fresh.values, &fresh.texts));
        assert_eq!((s.enabled, s.placement), (enabled, placement));
        assert!(!p.reset_settings(nick), "nothing left to change");
    }

    #[test]
    fn a_profile_comes_back_from_its_file_as_it_was() {
        let mut p = Profile::default();
        assert_eq!(Profile::parse(&p.to_toml()), Ok(p.clone()));
        assert_eq!(Profile::parse(""), Ok(Profile::default()));
        p.name = "pvp \"1\"".into();
        let fps = by_id("fps").unwrap();
        *p.state_mut(fps) = ModuleState {
            enabled: true,
            placement: Placement {
                anchor: Anchor::BottomRight,
                offset: [-12.5, -3.0],
                scale: 1.35,
            },
            values: vec![0, 0, 0xFFFF_FF55, 1, 0],
            texts: vec![String::new(); 5],
        };
        let keys = by_id("keystrokes").unwrap();
        p.state_mut(keys).enabled = true;
        p.state_mut(keys).placement.anchor = Anchor::Centre;
        let text = p.to_toml();
        assert_eq!(Profile::parse(&text), Ok(p.clone()), "{text}");
        assert!(text.contains(
            "[hud.fps]\nenabled = true\nplace = { anchor = \"bottom_right\", offset = [-12.5, -3.0], scale = 1.35 }\nbackground = false\nshadow = false\ncolor = \"#FFFF55\"\nlows = true\nspace_style = false\n"
        ), "{text}");
        assert!(text.contains("anchor = \"center\""));
    }

    #[test]
    fn the_status_modules_settings_come_back_from_the_file() {
        let mut p = Profile::default();
        let effects = by_id("potion_effects").unwrap();
        let armour = by_id("armour_status").unwrap();
        let text = p.to_toml();
        assert!(
            text.contains("layout = \"vertical\"\nicon = true\nname = true\ntime = true\nsort = \"game\"\nblink = true\nhidden = false\ntime_color = \"#808080\"\n"),
            "{text}"
        );
        assert!(
            text.contains("durability = \"number\"\ncount = false\nwarn_below = 10\nwarn_color = \"#FF5555\"\n"),
            "{text}"
        );
        p.state_mut(effects).enabled = true;
        p.state_mut(effects).values = vec![0, 1, 3, 1, 0, 1, 0, 2, 0, 1, 0x80AB_CDEF, 1];
        p.state_mut(armour).values = vec![1, 0, 0, 1, 1, 0, 1, 2, 1, 10, 0xFF12_3456, 0];
        let text = p.to_toml();
        assert_eq!(Profile::parse(&text), Ok(p.clone()), "{text}");
        assert!(text.contains("sort = \"name\""), "{text}");
        assert!(text.contains("time_color = \"#80ABCDEF\""), "{text}");
        assert!(
            text.contains("warn_below = 50\nwarn_color = \"#123456\""),
            "{text}"
        );
        // Out of range: the default.
        let p =
            Profile::parse("[hud.armour_status]\nwarn_below = 55\nwarn_color = \"red\"\n").unwrap();
        assert_eq!(p.state(armour).values[9..11], [2, 0xFFFF_5555]);
    }

    #[test]
    fn what_a_file_says_wrongly_takes_its_default() {
        let d = Profile::default();
        let fps = by_id("fps").unwrap();
        let p = Profile::parse(
            "[hud.fps]\nenabled = \"yes\"\ncolor = \"plaid\"\nlows = 3\n\
             place = { anchor = \"middle\", offset = [900.0, 1], scale = 40 }\n\
             [hud.ping]\nplace = { anchor = \"right\", offset = [1e30, nan] }\n\
             [hud.keystrokes]\nplace = { anchor = \"right\", offset = [-70000, 2], scale = 0.01 }\n",
        )
        .unwrap();
        let s = p.state(fps);
        assert_eq!((s.enabled, &s.values), (false, &d.state(fps).values));
        // An anchor that is none: the offset is not taken either; the size is its own.
        assert_eq!(
            s.placement,
            Placement {
                scale: 3.0,
                ..d.state(fps).placement
            }
        );
        // An offset that is no number: neither.
        let ping = by_id("ping").unwrap();
        assert_eq!(p.state(ping).placement, d.state(ping).placement);
        let keys = p.state(by_id("keystrokes").unwrap()).placement;
        assert_eq!(
            (keys.anchor, keys.offset, keys.scale),
            (Anchor::Right, [-MAX_OFFSET, 2.0], 0.5)
        );
        assert!(matches!(
            Profile::parse("[hud\n"),
            Err(ParseError::Syntax(_))
        ));
        // Not tables where tables belong: nothing.
        assert_eq!(Profile::parse("hud = 3\nprofile = \"x\"\n"), Ok(d));
    }

    #[test]
    fn what_a_file_holds_besides_is_kept() {
        let text = "schema = 1\nnote = \"mine\"\n\n[profile]\nname = \"a\"\nauto_servers = [\"*.example.org\"]\n\n\
            [hud.fps]\nenabled = true\nupdate_hz = 4\nstyle = { text = \"#E8ECF8\", shadow = true }\n\n\
            [hud.minimap]\nenabled = true\n\"odd key\" = 1\n\n[hud]\nscale = 2\n\n[mods.zoom]\nfactor = 4.0\n";
        let p = Profile::parse(text).unwrap();
        assert!(p.state(by_id("fps").unwrap()).enabled);
        let again = p.to_toml();
        for kept in [
            "note = \"mine\"",
            "auto_servers = [\"*.example.org\"]",
            "update_hz = 4",
            "style = { shadow = true, text = \"#E8ECF8\" }",
            "[hud.minimap]\nenabled = true\n\"odd key\" = 1",
            "[hud]\nscale = 2",
            "[mods]\nzoom = { factor = 4.0 }",
        ] {
            assert!(again.contains(kept), "{kept}: {again}");
        }
        // And it reads as the same again.
        let read: toml::Table = again.parse().unwrap();
        assert_eq!(read["schema"].as_integer(), Some(SCHEMA));
        assert_eq!(Profile::parse(&again), Ok(p));
    }

    #[test]
    fn a_text_colour_written_by_name_keeps_its_colour() {
        let colour = |p: &Profile, id: &str| {
            let m = by_id(id).unwrap();
            let k = MODULES[m].settings().iter().position(|s| s.key == "color");
            p.state(m).values[k.unwrap()]
        };
        let p = Profile::parse(
            "[hud.fps]\ncolor = \"gold\"\n[hud.ping]\ncolor = \"purple\"\n\
             [hud.coordinates]\ncolor = \"#80ff0000\"\n[hud.keystrokes]\ncolor = \"plaid\"\n",
        )
        .unwrap();
        assert_eq!(colour(&p, "fps"), 0xFFFF_AA00);
        assert_eq!(colour(&p, "ping"), 0xFFFF_55FF);
        assert_eq!(colour(&p, "coordinates"), 0x80FF_0000);
        // What is no colour: the default, white.
        assert_eq!(colour(&p, "keystrokes"), 0xFFFF_FFFF);
        // Written back as the colour itself, and read so again.
        let text = p.to_toml();
        assert!(text.contains("[hud.fps]\nenabled = false\n"), "{text}");
        assert!(text.contains("color = \"#FFAA00\"\n"), "{text}");
        assert!(text.contains("color = \"#80FF0000\"\n"), "{text}");
        assert_eq!(Profile::parse(&text), Ok(p));
    }

    #[test]
    fn a_profiles_name_icon_and_servers_come_back_from_its_file() {
        let mut p = Profile::default();
        assert_eq!(p.name, "Default");
        p.name = "PvP".into();
        p.icon = Some("minecraft:diamond_sword".into());
        p.servers = vec!["play.example.org".into(), "*.example.net:25566".into()];
        let text = p.to_toml();
        assert!(
            text.contains("[profile]\nname = \"PvP\"\nicon = \"minecraft:diamond_sword\"\n"),
            "{text}"
        );
        assert!(
            text.contains("servers = [\"play.example.org\", \"*.example.net:25566\"]\n"),
            "{text}"
        );
        assert_eq!(Profile::parse(&text), Ok(p));
        // The old files' name is the default's; what is no item or no server is left
        // out, and what is no list kept as it was.
        let p = Profile::parse(
            "[profile]\nname = \"default\"\nicon = \"Diamond Sword\"\n\
             servers = [\" a.org \", \"\", \"A.ORG\", 3, \"b.org\"]\n",
        )
        .unwrap();
        assert_eq!((p.name.as_str(), &p.icon), ("Default", &None));
        assert_eq!(p.servers, ["a.org", "b.org"]);
        let p =
            Profile::parse("[profile]\nicon = \"TOTEM_of_undying\"\nservers = \"x\"\n").unwrap();
        assert_eq!(p.icon.as_deref(), Some("minecraft:totem_of_undying"));
        assert!(p.servers.is_empty());
        assert!(p.to_toml().contains("servers = []\n"));
        // (The text that was no list, kept beside; written after the profile's own.)
        let text = p.to_toml();
        assert!(text.contains("servers = \"x\""), "{text}");
    }

    #[test]
    fn servers_match_by_host_port_and_wildcard() {
        let yes = [
            ("play.example.org", "play.example.org"),
            ("play.example.org", "PLAY.Example.org."),
            ("play.example.org", "play.example.org:25570"),
            ("play.example.org:25565", "play.example.org"),
            ("*.example.org", "example.org"),
            ("*.example.org", "eu.play.example.org:1234"),
            ("127.0.0.1:25566", "127.0.0.1:25566"),
            ("[::1]", "[::1]:25565"),
        ];
        let no = [
            ("play.example.org", "example.org"),
            ("play.example.org:25566", "play.example.org"),
            ("*.example.org", "badexample.org"),
            ("*.example.org", "example.org.evil.net"),
            ("example.org", "play.example.org"),
            ("", "example.org"),
            ("*.", "example.org"),
        ];
        for (pattern, address) in yes {
            assert!(server_matches(pattern, address), "{pattern} {address}");
        }
        for (pattern, address) in no {
            assert!(!server_matches(pattern, address), "{pattern} {address}");
        }
        assert_eq!(
            servers_from_line(" a.org, b.org;c.org  a.ORG ,,"),
            ["a.org", "b.org", "c.org"]
        );
        assert_eq!(
            servers_line(&servers_from_line("a.org b.org")),
            "a.org, b.org"
        );
        let p = Profile {
            servers: servers_from_line("*.hypixel.net"),
            ..Profile::default()
        };
        assert!(p.used_on("mc.hypixel.net") && !p.used_on("localhost"));
    }

    #[test]
    fn a_profiles_file_name_comes_from_its_name_and_is_free() {
        let none = |_: &str| false;
        assert_eq!(file_stem("PvP Ranked!", none), "pvp_ranked");
        assert_eq!(file_stem("  ", none), "profile");
        assert_eq!(file_stem("Ünïcode ☆", none), "n_code");
        assert_eq!(file_stem("con", none), "con_profile");
        assert_eq!(file_stem(&"x".repeat(50), none).len(), 32);
        let taken = |s: &str| ["pvp", "pvp_2"].contains(&s);
        assert_eq!(file_stem("PvP", taken), "pvp_3");
        let names = ["PvP", "pvp 2", "Building"];
        assert_eq!(unique_name("PvP", names.iter().copied()), "PvP 3");
        assert_eq!(unique_name("New", names.iter().copied()), "New");
        let long = "y".repeat(40);
        let n = unique_name(&long, [&*"y".repeat(32)].into_iter());
        assert_eq!((n.chars().count(), n.ends_with(" 2")), (32, true));
        assert_eq!(
            item_id_clean("minecraft:Stone"),
            Some("minecraft:stone".into())
        );
        assert_eq!(
            item_id_clean("my_pack:icons/star"),
            Some("my_pack:icons/star".into())
        );
        assert_eq!(item_id_clean("a b"), None);
        assert_eq!(item_id_clean(":x"), None);
    }

    #[test]
    fn a_newer_versions_file_is_left_alone() {
        let e = Profile::parse("schema = 3\n[hud.fps]\nenabled = true\n").unwrap_err();
        assert_eq!(e, ParseError::Newer(3));
        assert!(e.to_string().contains("schema 3"), "{e}");
        // An older or unmarked one is read.
        assert!(Profile::parse("schema = 0\n").is_ok());
        assert!(Profile::parse("schema = \"one\"\n").is_ok());
    }

    #[test]
    fn the_games_parts_start_on_and_a_schema_1_file_keeps_what_it_showed() {
        let d = Profile::default();
        let on: Vec<&str> = MODULES
            .iter()
            .enumerate()
            .filter(|(i, _)| d.state(*i).enabled)
            .map(|(_, m)| m.id())
            .collect();
        assert_eq!(
            on,
            [
                "chat",
                "boss_bar",
                "player_list",
                "scoreboard",
                "action_bar",
                "titles"
            ]
        );
        let (chat, bosses, list, board) = (
            by_id("chat").unwrap(),
            by_id("boss_bar").unwrap(),
            by_id("player_list").unwrap(),
            by_id("scoreboard").unwrap(),
        );
        // Schema 1 (as the files it wrote were): the chat off, moved and stamped (it
        // showed as the game's, where the game puts it); the boss bars on and hidden;
        // the list on and moved; no sidebar at all; the frame rate off.
        let old = "schema = 1\n\
            [hud.fps]\nenabled = false\n\
            [hud.chat]\nenabled = false\nplace = { anchor = \"top_left\", offset = [4.0, 4.0], scale = 1.5 }\n\
            timestamps = \"seconds\"\nnote = \"mine\"\n\
            [hud.boss_bar]\nenabled = true\nhide = true\n\
            [hud.player_list]\nenabled = true\nplace = { anchor = \"left\", offset = [2.0, 0.0], scale = 1.0 }\n";
        let p = Profile::parse(old).unwrap();
        assert_eq!(p.state(chat), d.state(chat));
        assert!(!p.state(bosses).enabled);
        assert!(p.state(list).enabled);
        assert_eq!(p.state(list).placement.anchor, Anchor::Left);
        assert_eq!(p.state(board), d.state(board));
        assert!(!p.state(by_id("fps").unwrap()).enabled);
        // What it did not know is kept; the old Hide is not.
        let text = p.to_toml();
        assert!(text.contains("note = \"mine\""), "{text}");
        assert!(!text.contains("hide ="), "{text}");
        assert!(
            text.starts_with("#") && text.contains("\nschema = 2\n"),
            "{text}"
        );
        // Written again, it is of schema 2: off is off.
        let mut off = p.clone();
        off.state_mut(chat).enabled = false;
        assert_eq!(Profile::parse(&off.to_toml()), Ok(off));
        // A boss bar off with Hide was the game's: on now. Without a schema (a file
        // written by hand), off is off.
        let p =
            Profile::parse("schema = 1\n[hud.boss_bar]\nenabled = false\nhide = true\n").unwrap();
        assert!(p.state(bosses).enabled);
        let p = Profile::parse("[hud.chat]\nenabled = false\n").unwrap();
        assert!(!p.state(chat).enabled);
    }
}
