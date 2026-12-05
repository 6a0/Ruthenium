//! What the packs screen knows of a pack before it is loaded: whether vanilla lists it at
//! all, what it says of itself, how compatible it is with this version, and which of its
//! overlays apply (`Pack.readPackMetadata`, Pack.java:50-76).
//!
//! `pack.mcmeta` is read as vanilla reads it (`ResourceMetadata.fromJsonStream`): one JSON
//! object, anything after it ignored. Its `pack` section goes through the client's codec
//! (`PackMetadataSection.CLIENT_TYPE`: a description and `PackFormat.packCodec`'s range);
//! where that fails, through the fallback (the description alone, an unknown version). A
//! pack whose `pack` section is missing, or whose description, `features` or `overlays`
//! can't be read, is not listed. The check is golden-tested against vanilla's own classes
//! (`pack_meta_golden.rs`, from research/tools/PackMetaGolden.java).

use serde_json::Value;

use crate::pack::{PACK_FORMAT, PackFormat};

/// `PackFormat.lastPreMinorVersion(CLIENT_RESOURCES)` (PackFormat.java:65-70): the last
/// format of resource packs without minor versions.
pub const LAST_PRE_MINOR: i32 = 64;
/// `PackCompatibility.UNKNOWN_VERSION`: a range starting here is no version at all.
const UNKNOWN_VERSION: i32 = i32::MAX;
/// How deep a description may nest before it is refused (Gson itself stops at 512; a
/// pack's title never needs more than a few).
const MAX_COMPONENT_DEPTH: usize = 64;
/// The feature flags 26.3 knows (`FeatureFlags`, FeatureFlags.java:34-37).
const FEATURE_FLAGS: [&str; 4] = [
    "minecraft:vanilla",
    "minecraft:trade_rebalance",
    "minecraft:redstone_experiments",
    "minecraft:minecart_improvements",
];

/// `PackCompatibility`: how a pack's declared versions compare with the game's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compatibility {
    TooOld,
    TooNew,
    Unknown,
    Compatible,
}

impl Compatibility {
    /// `PackCompatibility.forVersion` (PackCompatibility.java:29-37).
    pub fn for_version(min: Format, max: Format, game: Format) -> Compatibility {
        if min.major == UNKNOWN_VERSION {
            Compatibility::Unknown
        } else if max < game {
            Compatibility::TooOld
        } else if game < min {
            Compatibility::TooNew
        } else {
            Compatibility::Compatible
        }
    }

    pub fn is_compatible(self) -> bool {
        self == Compatibility::Compatible
    }

    /// Its key in vanilla's language: `pack.incompatible.<key>` (the line the packs
    /// screen shows) and `pack.incompatible.confirm.<key>` (the question asked).
    pub fn key(self) -> &'static str {
        match self {
            Compatibility::TooOld => "old",
            Compatibility::TooNew => "new",
            Compatibility::Unknown => "unknown",
            Compatibility::Compatible => "compatible",
        }
    }

    /// `pack.incompatible.<key>` in vanilla's English (en_us.json): the line an
    /// incompatible pack shows on hover.
    pub fn description(self) -> &'static str {
        match self {
            Compatibility::TooOld => "(Made for an older version of Minecraft)",
            Compatibility::TooNew => "(Made for a newer version of Minecraft)",
            Compatibility::Unknown => "(Broken or incompatible)",
            Compatibility::Compatible => "",
        }
    }

    /// `pack.incompatible.confirm.<key>` in vanilla's English: why selecting it asks.
    pub fn confirmation(self) -> &'static str {
        match self {
            Compatibility::TooOld => {
                "This pack was made for an older version of Minecraft and may no longer work correctly."
            }
            Compatibility::TooNew => {
                "This pack was made for a newer version of Minecraft and may not work correctly."
            }
            Compatibility::Unknown => {
                "This pack is broken or made for an unknown version of Minecraft and may not work correctly."
            }
            Compatibility::Compatible => "",
        }
    }
}

/// A pack format as vanilla compares them: `major.minor`, signed (`PackFormat` holds
/// ints; a `pack_format` may be negative).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Format {
    pub major: i32,
    pub minor: i32,
}

impl Format {
    const fn of(major: i32) -> Format {
        Format { major, minor: 0 }
    }

    /// The game's own format (97.1).
    pub fn game() -> Format {
        let PackFormat { major, minor } = PACK_FORMAT;
        Format {
            major: major as i32,
            minor: minor as i32,
        }
    }
}

/// What vanilla knows of a pack it lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    /// `pack.description`: a text component.
    pub description: Value,
    pub compatibility: Compatibility,
    /// The overlays that apply to 26.3, in the order listed (`overlaysForVersion`).
    pub overlays: Vec<String>,
}

/// Reads a pack's `pack.mcmeta` as vanilla does: the pack as the packs screen lists it,
/// or why it isn't listed.
pub fn read_listing(bytes: &[u8]) -> Result<Listing, String> {
    read_listing_for(bytes, Format::game())
}

/// [`read_listing`] for a game of format `game`.
pub fn read_listing_for(bytes: &[u8], game: Format) -> Result<Listing, String> {
    let meta = first_object(bytes)?;
    let pack = meta.get("pack").ok_or("no \"pack\" section")?;
    // The client's codec, else the fallback (`Pack.readPackMetadata`'s catch).
    let (description, range) = match client_section(pack) {
        Ok(v) => v,
        Err(_) => {
            let description = pack_description(pack)?;
            (
                description,
                (Format::of(UNKNOWN_VERSION), Format::of(UNKNOWN_VERSION)),
            )
        }
    };
    if let Some(f) = meta.get("features") {
        features(f)?;
    }
    let compatibility = Compatibility::for_version(range.0, range.1, game);
    let overlays = match meta.get("overlays") {
        Some(o) => overlays_for(o, game)?,
        None => Vec::new(),
    };
    Ok(Listing {
        description: description.clone(),
        compatibility,
        overlays,
    })
}

/// `GsonHelper.parse`: the first JSON value, which must be an object; what follows it is
/// never read. A byte-order mark is skipped.
fn first_object(bytes: &[u8]) -> Result<serde_json::Map<String, Value>, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut values = serde_json::Deserializer::from_slice(bytes).into_iter::<Value>();
    match values.next() {
        Some(Ok(Value::Object(m))) => Ok(m),
        Some(Ok(_)) => Err("pack.mcmeta is not a JSON object".into()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("pack.mcmeta is empty".into()),
    }
}

/// The fallback codec: the description alone.
fn pack_description(pack: &Value) -> Result<&Value, String> {
    let d = pack
        .as_object()
        .ok_or("\"pack\" is not an object")?
        .get("description")
        .ok_or("no description")?;
    component(d, 0)?;
    Ok(d)
}

/// `PackMetadataSection.CLIENT_TYPE`: the description and the range of formats.
fn client_section(pack: &Value) -> Result<(&Value, (Format, Format)), String> {
    let description = pack_description(pack)?;
    let p = pack.as_object().ok_or("not an object")?;
    let f = Intermediary {
        min: p.get("min_format").map(|v| format(v, 0)).transpose()?,
        max: p
            .get("max_format")
            .map(|v| format(v, i32::MAX))
            .transpose()?,
        format: p.get("pack_format").map(java_int).transpose()?,
        supported: p.get("supported_formats").map(int_range).transpose()?,
    };
    let range = f.validate(true, false)?;
    Ok((description, range))
}

/// `PackFormat.IntermediaryFormat`.
#[derive(Debug, Clone, Copy)]
struct Intermediary {
    min: Option<Format>,
    max: Option<Format>,
    format: Option<i32>,
    supported: Option<(i32, i32)>,
}

impl Intermediary {
    /// `effectiveMinMajorVersion`.
    fn effective_min_major(&self) -> i32 {
        match (self.min, self.supported) {
            (Some(m), Some(s)) => m.major.min(s.0),
            (Some(m), None) => m.major,
            (None, Some(s)) => s.0,
            (None, None) => UNKNOWN_VERSION,
        }
    }

    /// `validate` for resource packs (PackFormat.java:125-150).
    fn validate(
        &self,
        has_pack_format: bool,
        require_old: bool,
    ) -> Result<(Format, Format), String> {
        if self.min.is_some() != self.max.is_some() {
            return Err("must declare both min_format and max_format".into());
        }
        if require_old && self.supported.is_none() {
            return Err("missing the old field".into());
        }
        if let (Some(min), Some(max)) = (self.min, self.max) {
            return self.validate_new(min, max, has_pack_format, require_old);
        }
        if let Some((min, max)) = self.supported {
            if max > LAST_PRE_MINOR {
                return Err("newer than 64 without min_format and max_format".into());
            }
            if has_pack_format {
                let main = self.format.ok_or("no pack_format")?;
                check_main(main, min, max)?;
            }
            return Ok((Format::of(min), Format::of(max)));
        }
        if has_pack_format && let Some(main) = self.format {
            return if main > LAST_PRE_MINOR {
                Err("newer than 64 without min_format and max_format".into())
            } else {
                Ok((Format::of(main), Format::of(main)))
            };
        }
        Err("no format version information".into())
    }

    /// `validateNewFormat` (PackFormat.java:152-258).
    fn validate_new(
        &self,
        min: Format,
        max: Format,
        has_pack_format: bool,
        require_old: bool,
    ) -> Result<(Format, Format), String> {
        if min > max {
            return Err("min_format is greater than max_format".into());
        }
        if min.major > LAST_PRE_MINOR && !require_old {
            if self.supported.is_some() {
                return Err("the old field is deprecated from format 65".into());
            }
            if has_pack_format && let Some(main) = self.format {
                check_main(main, min.major, max.major)?;
            }
        } else {
            let (old_min, old_max) = self
                .supported
                .ok_or("formats 15 to 64 need the old field")?;
            if old_min != min.major {
                return Err("the old field's start differs from min_format".into());
            }
            if old_max != max.major && old_max != LAST_PRE_MINOR {
                return Err("the old field's end differs from max_format".into());
            }
            if has_pack_format {
                let main = self.format.ok_or("no pack_format")?;
                check_main(main, min.major, max.major)?;
            }
        }
        Ok((min, max))
    }
}

/// `validatePackFormatForRange`.
fn check_main(main: i32, min: i32, max: i32) -> Result<(), String> {
    if main < min || main > max {
        Err(format!("pack_format {main} is outside {min} to {max}"))
    } else if main < 15 {
        Err("multi-version packs can't start below 15".into())
    } else {
        Ok(())
    }
}

/// `Codec.INT` over Gson's JSON (`JsonOps.getNumberValue`): a number as
/// `LazilyParsedNumber.intValue` reads it (an int, else a long cut to 32 bits, else the
/// decimal's integer part cut to 32 bits), a boolean as 1 or 0.
fn java_int(v: &Value) -> Result<i32, String> {
    match v {
        Value::Bool(b) => Ok(i32::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i as i32)
            } else if let Some(u) = n.as_u64() {
                Ok(u as i32)
            } else {
                let f = n.as_f64().ok_or("not a number")?;
                // BigDecimal.intValue: the integer part's low 32 bits.
                let t = f.trunc();
                if t.abs() < 9.2e18 {
                    Ok(t as i64 as i32)
                } else {
                    Ok(0)
                }
            }
        }
        _ => Err("not a number".into()),
    }
}

/// `ExtraCodecs.NON_NEGATIVE_INT`.
fn non_negative(v: &Value) -> Result<i32, String> {
    let n = java_int(v)?;
    if n < 0 {
        Err(format!("{n} is negative"))
    } else {
        Ok(n)
    }
}

/// `PackFormat.fullCodec(default_minor)`: `major`, `[major]` or `[major, minor, ...]`
/// (a list of 1 to 256 non-negative ints, the first two used).
fn format(v: &Value, default_minor: i32) -> Result<Format, String> {
    match v {
        Value::Array(a) => {
            if a.is_empty() || a.len() > 256 {
                return Err("a format list of 1 to 256 numbers".into());
            }
            let n: Vec<i32> = a.iter().map(non_negative).collect::<Result<_, _>>()?;
            Ok(Format {
                major: n[0],
                minor: n.get(1).copied().unwrap_or(default_minor),
            })
        }
        v => Ok(Format {
            major: non_negative(v)?,
            minor: default_minor,
        }),
    }
}

/// `InclusiveRange.codec(Codec.INT)` (`ExtraCodecs.intervalCodec`): one int, a list of
/// exactly two, or `{min_inclusive, max_inclusive}`; the start no greater than the end.
fn int_range(v: &Value) -> Result<(i32, i32), String> {
    let (min, max) = match v {
        Value::Array(a) => {
            if a.len() != 2 {
                return Err("a range of two numbers".into());
            }
            (java_int(&a[0])?, java_int(&a[1])?)
        }
        Value::Object(o) => (
            java_int(o.get("min_inclusive").ok_or("no min_inclusive")?)?,
            java_int(o.get("max_inclusive").ok_or("no max_inclusive")?)?,
        ),
        v => {
            let n = java_int(v)?;
            (n, n)
        }
    };
    if min > max {
        return Err("min_inclusive is greater than max_inclusive".into());
    }
    Ok((min, max))
}

/// `FeatureFlagsMetadataSection`: `{"enabled": [ids]}`, every id a flag 26.3 knows.
fn features(v: &Value) -> Result<(), String> {
    let enabled = v
        .get("enabled")
        .and_then(Value::as_array)
        .ok_or("features: no \"enabled\" list")?;
    for id in enabled {
        let id = id.as_str().ok_or("features: not an id")?;
        let full = identifier(id).ok_or_else(|| format!("features: bad id {id}"))?;
        if !FEATURE_FLAGS.contains(&full.as_str()) {
            return Err(format!("features: unknown flag {id}"));
        }
    }
    Ok(())
}

/// `Identifier.CODEC`: `namespace:path` (no namespace: `minecraft`), in full.
fn identifier(s: &str) -> Option<String> {
    let (ns, path) = s.split_once(':').unwrap_or(("minecraft", s));
    let ns = if ns.is_empty() { "minecraft" } else { ns };
    let ns_ok = ns
        .bytes()
        .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    let path_ok = path
        .bytes()
        .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'));
    (ns_ok && path_ok).then(|| format!("{ns}:{path}"))
}

/// `OverlayMetadataSection` for resource packs, and the overlays that apply to `game`:
/// every entry's directory must be a plain name and its range valid
/// (`PackFormat.validateHolderList`), or the section (and the pack) can't be read.
fn overlays_for(v: &Value, game: Format) -> Result<Vec<String>, String> {
    let entries = v
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("overlays: no \"entries\" list")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for e in entries {
        let o = e.as_object().ok_or("overlays: an entry is not an object")?;
        let dir = o
            .get("directory")
            .and_then(Value::as_str)
            .filter(|d| {
                !d.is_empty()
                    && d.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
            })
            .ok_or("overlays: bad directory")?;
        let min = o.get("min_format").map(|v| format(v, 0)).transpose()?;
        let f = Intermediary {
            min,
            max: o
                .get("max_format")
                .map(|v| format(v, i32::MAX))
                .transpose()?,
            format: min.map(|m| m.major),
            supported: o.get("formats").map(int_range).transpose()?,
        };
        parsed.push((dir, f));
    }
    let min_version = parsed
        .iter()
        .map(|(_, f)| f.effective_min_major())
        .min()
        .unwrap_or(UNKNOWN_VERSION);
    let mut out = Vec::new();
    for (dir, f) in parsed {
        if f.min.is_none() && f.max.is_none() && f.supported.is_none() {
            // "Unknown or broken overlay entry": left out.
            continue;
        }
        let (min, max) = f.validate(false, min_version <= LAST_PRE_MINOR)?;
        if min <= game && game <= max {
            out.push(dir.to_owned());
        }
    }
    Ok(out)
}

/// Whether `v` reads as a text component (`ComponentSerialization.CODEC`): a string, a
/// non-empty list of components, or an object with content (`text`, `translate`,
/// `keybind`, `score`, `selector`, `nbt` or `object`) whose style and `extra` read.
pub fn component(v: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_COMPONENT_DEPTH {
        return Err("a component nested too deeply".into());
    }
    match v {
        Value::String(_) => Ok(()),
        Value::Array(a) => {
            if a.is_empty() {
                return Err("an empty list".into());
            }
            a.iter().try_for_each(|c| component(c, depth + 1))
        }
        Value::Object(o) => {
            let text = |key: &str| -> Result<(), String> {
                match o.get(key) {
                    Some(Value::String(_)) => Ok(()),
                    _ => Err(format!("\"{key}\" is not a string")),
                }
            };
            let typed = o.get("type").and_then(Value::as_str);
            let content = typed.or_else(|| {
                [
                    "text",
                    "translate",
                    "keybind",
                    "score",
                    "selector",
                    "nbt",
                    "object",
                ]
                .into_iter()
                .find(|k| o.contains_key(*k))
                .or_else(|| {
                    (o.contains_key("sprite") || o.contains_key("player")).then_some("object")
                })
            });
            match content {
                Some("text") => text("text")?,
                Some("translate") => {
                    text("translate")?;
                    if o.contains_key("fallback") {
                        text("fallback")?;
                    }
                    if let Some(with) = o.get("with") {
                        let args = with.as_array().ok_or("\"with\" is not a list")?;
                        for a in args {
                            match a {
                                Value::Bool(_) | Value::Number(_) => {}
                                a => component(a, depth + 1)?,
                            }
                        }
                    }
                }
                Some("keybind") => text("keybind")?,
                Some("score") => {
                    let s = o.get("score").ok_or("no score")?;
                    for k in ["name", "objective"] {
                        if !s.get(k).is_some_and(Value::is_string) {
                            return Err(format!("score: no {k}"));
                        }
                    }
                }
                Some("selector") => {
                    text("selector")?;
                    if let Some(s) = o.get("separator") {
                        component(s, depth + 1)?;
                    }
                }
                Some("nbt") => {
                    text("nbt")?;
                    if !["block", "entity", "storage"]
                        .iter()
                        .any(|k| o.get(*k).is_some_and(Value::is_string))
                    {
                        return Err("nbt: no source".into());
                    }
                }
                Some("object") => {
                    if !(o.contains_key("sprite") || o.contains_key("player")) {
                        return Err("object: no sprite or player".into());
                    }
                }
                _ => return Err("a component with no content".into()),
            }
            style(o, depth)?;
            if let Some(extra) = o.get("extra") {
                let a = extra.as_array().ok_or("\"extra\" is not a list")?;
                if a.is_empty() {
                    return Err("\"extra\" is empty".into());
                }
                a.iter().try_for_each(|c| component(c, depth + 1))?;
            }
            Ok(())
        }
        _ => Err("not a component".into()),
    }
}

/// `Style.Serializer.MAP_CODEC`: each style field present reads.
fn style(o: &serde_json::Map<String, Value>, depth: usize) -> Result<(), String> {
    for flag in [
        "bold",
        "italic",
        "underlined",
        "strikethrough",
        "obfuscated",
    ] {
        match o.get(flag) {
            None | Some(Value::Bool(_)) | Some(Value::Number(_)) => {}
            Some(_) => return Err(format!("\"{flag}\" is not a boolean")),
        }
    }
    if let Some(c) = o.get("color") {
        let c = c.as_str().ok_or("\"color\" is not a string")?;
        let named = [
            "black",
            "dark_blue",
            "dark_green",
            "dark_aqua",
            "dark_red",
            "dark_purple",
            "gold",
            "gray",
            "dark_gray",
            "blue",
            "green",
            "aqua",
            "red",
            "light_purple",
            "yellow",
            "white",
        ];
        let hex = c.strip_prefix('#').is_some_and(|h| {
            !h.is_empty()
                && h.len() <= 8
                && u32::from_str_radix(h, 16).is_ok_and(|v| v <= 0xFF_FFFF)
        });
        if !named.contains(&c) && !hex {
            return Err(format!("bad colour {c}"));
        }
    }
    if let Some(s) = o.get("shadow_color") {
        match s {
            Value::Number(_) => {}
            Value::Array(a) if a.len() == 4 && a.iter().all(Value::is_number) => {}
            _ => return Err("bad shadow_color".into()),
        }
    }
    if o.get("insertion").is_some_and(|v| !v.is_string()) {
        return Err("\"insertion\" is not a string".into());
    }
    if let Some(f) = o.get("font") {
        f.as_str().and_then(identifier).ok_or("bad font")?;
    }
    if let Some(h) = o.get("hover_event") {
        let action = h
            .get("action")
            .and_then(Value::as_str)
            .ok_or("hover: no action")?;
        match action {
            "show_text" => component(h.get("value").ok_or("hover: no value")?, depth + 1)?,
            "show_item" | "show_entity" => {}
            _ => return Err(format!("hover: unknown action {action}")),
        }
    }
    if let Some(c) = o.get("click_event") {
        let action = c
            .get("action")
            .and_then(Value::as_str)
            .ok_or("click: no action")?;
        let field = match action {
            "open_url" => "url",
            "open_file" => "path",
            "run_command" | "suggest_command" => "command",
            "copy_to_clipboard" => "value",
            "change_page" | "show_dialog" | "custom" => "",
            _ => return Err(format!("click: unknown action {action}")),
        };
        if !field.is_empty() && !c.get(field).is_some_and(Value::is_string) {
            return Err(format!("click: no {field}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod golden;

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> String {
        match read_listing(s.as_bytes()) {
            Err(_) => "-".into(),
            Ok(l) => {
                let c = match l.compatibility {
                    Compatibility::TooOld => "TOO_OLD",
                    Compatibility::TooNew => "TOO_NEW",
                    Compatibility::Unknown => "UNKNOWN",
                    Compatibility::Compatible => "COMPATIBLE",
                };
                let text = match &l.description {
                    Value::String(s) => s.clone(),
                    _ => "*".into(),
                };
                format!("{c}|{text}|{}", l.overlays.join(","))
            }
        }
    }

    /// Every case of vanilla's own `Pack.readPackMetadata`: listed or not, the
    /// compatibility, the overlays, and a plain description's text.
    #[test]
    fn listings_match_vanillas() {
        let mut wrong = Vec::new();
        for (mcmeta, expected) in golden::CASES {
            let got = read(mcmeta);
            let ok = if got.contains("|*|") {
                // A component description: its text is the screen's to make.
                let (gc, go) = (got.split('|').next(), got.rsplit('|').next());
                let mut e = expected.split('|');
                (gc, go) == (e.next(), expected.rsplit('|').next()) && *expected != "-"
            } else {
                got == *expected
            };
            if !ok {
                wrong.push(format!(
                    "{mcmeta}\n  vanilla {expected:?}\n  ours    {got:?}"
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} differ:\n{}",
            wrong.len(),
            golden::CASES.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn compatibility_is_vanillas_for_97_1() {
        let g = Format::game();
        assert_eq!(
            g,
            Format {
                major: 97,
                minor: 1
            }
        );
        let f = |major, minor| Format { major, minor };
        let c = |a, b| Compatibility::for_version(a, b, g);
        assert_eq!(c(f(97, 0), f(97, 0)), Compatibility::TooOld);
        assert_eq!(c(f(97, 1), f(97, 1)), Compatibility::Compatible);
        assert_eq!(c(f(97, 2), f(98, 0)), Compatibility::TooNew);
        assert_eq!(c(f(15, 0), f(i32::MAX, 0)), Compatibility::Compatible);
        assert_eq!(c(f(i32::MAX, 0), f(i32::MAX, 0)), Compatibility::Unknown);
    }
}
