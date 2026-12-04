//! A HUD profile: every module's state (shown or not, where, its settings), and the TOML
//! file it is kept in.
//!
//! ```toml
//! schema = 2
//!
//! [profile]
//! name = "default"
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

use crate::module::{HudModule, Kind, MODULES, SettingDef};
use crate::place::{Anchor, Placement, clamp_scale};

/// The file's layout version; a change that old versions would misread raises it.
pub const SCHEMA: i64 = 2;

/// The profile every installation starts with.
pub const DEFAULT_NAME: &str = "default";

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
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name: String,
    /// By the modules' places in [`MODULES`].
    states: Vec<ModuleState>,
    /// What each module's table held besides.
    unknown: Vec<toml::Table>,
    /// What the file held besides: its own keys, without `schema`, `profile.name` and
    /// the modules there are.
    rest: toml::Table,
}

impl Default for Profile {
    /// Every module as it starts: on or off ([`HudModule::default_enabled`]), where it
    /// stands by default, with its default settings.
    fn default() -> Profile {
        Profile {
            name: DEFAULT_NAME.into(),
            states: MODULES
                .iter()
                .map(|m| ModuleState::default_of(*m))
                .collect(),
            unknown: vec![toml::Table::new(); MODULES.len()],
            rest: toml::Table::new(),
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
        Kind::Choice(options) => {
            let key = v.as_str()?;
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
                Some(toml::Value::String(name)) if !name.is_empty() => profile.name = name,
                _ => {}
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

    /// The state of the module at this place in [`MODULES`].
    pub fn state(&self, module: usize) -> &ModuleState {
        &self.states[module]
    }

    pub fn state_mut(&mut self, module: usize) -> &mut ModuleState {
        &mut self.states[module]
    }

    /// A module back where it stands by default, at its own size.
    pub fn reset_placement(&mut self, module: usize) {
        self.states[module].placement = MODULES[module].default_placement();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::by_id;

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
            values: vec![0, 0, 0xFFFF_FF55, 1],
            texts: vec![String::new(); 4],
        };
        let keys = by_id("keystrokes").unwrap();
        p.state_mut(keys).enabled = true;
        p.state_mut(keys).placement.anchor = Anchor::Centre;
        let text = p.to_toml();
        assert_eq!(Profile::parse(&text), Ok(p.clone()), "{text}");
        assert!(text.contains(
            "[hud.fps]\nenabled = true\nplace = { anchor = \"bottom_right\", offset = [-12.5, -3.0], scale = 1.35 }\nbackground = false\nshadow = false\ncolor = \"#FFFF55\"\nlows = true\n"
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
        p.state_mut(effects).values = vec![0, 1, 3, 1, 0, 1, 0, 2, 0, 1, 0x80AB_CDEF];
        p.state_mut(armour).values = vec![1, 0, 0, 1, 1, 0, 1, 2, 1, 10, 0xFF12_3456];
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
        assert_eq!(p.state(armour).values[9..], [2, 0xFFFF_5555]);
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
