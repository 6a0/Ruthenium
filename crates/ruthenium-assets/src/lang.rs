//! Language files (`lang/<code>.json`): a flat object of strings, as
//! `locale/Language.loadFromJson` reads one.

use std::collections::HashMap;
use std::fmt;

use serde::de::{Deserialize, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::Resources;
use crate::resources::Resource;

/// One language file's entries, no more than its pack's limits allow
/// ([`crate::Limits::lang_entries`], [`crate::Limits::json_bytes`]). Vanilla fails the
/// whole file (it is skipped with a warning) when it is not an object or a value is not a
/// string; so does this, and when it has more entries than the limit.
///
/// Deserializes directly into a `HashMap<String, String>` without an intermediate
/// `serde_json::Value` tree, stopping as soon as the entry cap or a non-string value is
/// hit.
pub fn read(file: &Resource<'_>) -> Result<HashMap<String, String>, String> {
    let max = file.limits().lang_entries;
    let text = file.text()?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let mut de = serde_json::Deserializer::from_str(text);
    let map = LangSeed { max }
        .deserialize(&mut de)
        .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(map)
}

/// The keys the game no longer has, and those it calls otherwise now
/// (`lang/deprecated.json`, `DeprecatedTranslationsInfo`): language files still say the
/// old ones, and the game looks texts up by the new.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deprecated {
    pub removed: Vec<String>,
    /// The old key and the new, in the file's order (two old keys may become one new
    /// one: the later wins).
    pub renamed: Vec<(String, String)>,
}

impl Deprecated {
    pub fn parse(text: &str) -> Result<Deprecated, String> {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let mut de = serde_json::Deserializer::from_str(text);
        let d = DeprecatedSeed
            .deserialize(&mut de)
            .map_err(|e| e.to_string())?;
        de.end().map_err(|e| e.to_string())?;
        Ok(d)
    }

    /// `applyToMap`: the removed keys go, and what an old key said is said by its new
    /// one (which says nothing where the old one is missing).
    pub fn apply(&self, translations: &mut HashMap<String, String>) {
        for key in &self.removed {
            translations.remove(key);
        }
        for (from, to) in &self.renamed {
            match translations.remove(from) {
                Some(value) => {
                    translations.insert(to.clone(), value);
                }
                None => {
                    translations.remove(to);
                }
            }
        }
    }
}

/// Applies the game's own `lang/deprecated.json` (the lowest pack's: the game reads it
/// from its jar, not from resource packs) to a language as the packs made it.
pub fn apply_deprecated(resources: &crate::Resources, translations: &mut HashMap<String, String>) {
    let Some(id) = crate::Id::minecraft("lang/deprecated.json") else {
        return;
    };
    let stack = resources.stack(&id);
    let Some(file) = stack.first() else {
        return;
    };
    match file.text().and_then(|t| Deprecated::parse(&t)) {
        Ok(d) => d.apply(translations),
        Err(e) => eprintln!("[ruthenium] lang/deprecated.json: {e}"),
    }
}

/// Streams a language file's string entries directly into `out`, skipping non-string
/// values without building an intermediate `serde_json::Value` tree.
///
/// If `max_bytes` is `Some(limit)` and the file's text is larger than `limit`, returns
/// `Err` before modifying `out`. New keys stop being added once `*added >= max_added`
/// (overrides of existing keys still apply). Returns the byte length of the file text.
pub fn merge_strings(
    file: &Resource<'_>,
    max_bytes: Option<usize>,
    max_added: usize,
    added: &mut usize,
    out: &mut HashMap<String, String>,
) -> Result<usize, String> {
    let text = file.text()?;
    let len = text.len();
    if max_bytes.is_some_and(|m| len > m) {
        return Err(format!("{len} bytes is past the language limit"));
    }
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let mut de = serde_json::Deserializer::from_str(text);
    MergeSeed {
        max_added,
        added,
        out,
    }
    .deserialize(&mut de)
    .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(len)
}

enum MaybeString {
    Str(String),
    Other,
}

impl<'de> Deserialize<'de> for MaybeString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeString;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(MaybeString::Str(v.to_owned()))
            }

            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(MaybeString::Str(v))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(MaybeString::Other)
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(MaybeString::Other)
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(MaybeString::Other)
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(MaybeString::Other)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(MaybeString::Other)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(MaybeString::Other)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(MaybeString::Other)
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct MergeSeed<'a> {
    max_added: usize,
    added: &'a mut usize,
    out: &'a mut HashMap<String, String>,
}

impl<'de> DeserializeSeed<'de> for MergeSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(MergeVisitor {
            max_added: self.max_added,
            added: self.added,
            out: self.out,
        })
    }
}

struct MergeVisitor<'a> {
    max_added: usize,
    added: &'a mut usize,
    out: &'a mut HashMap<String, String>,
}

impl<'de> Visitor<'de> for MergeVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((k, v)) = map.next_entry::<String, MaybeString>()? {
            let MaybeString::Str(s) = v else {
                continue;
            };
            if let Some(slot) = self.out.get_mut(&k) {
                *slot = s;
            } else if *self.added < self.max_added {
                self.out.insert(k, s);
                *self.added += 1;
            }
        }
        Ok(())
    }
}

struct LangSeed {
    max: usize,
}

impl<'de> DeserializeSeed<'de> for LangSeed {
    type Value = HashMap<String, String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(LangVisitor { max: self.max })
    }
}

struct LangVisitor {
    max: usize,
}

impl<'de> Visitor<'de> for LangVisitor {
    type Value = HashMap<String, String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object of strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = HashMap::new();
        while let Some(k) = map.next_key::<String>()? {
            if out.len() >= self.max && !out.contains_key(&k) {
                return Err(serde::de::Error::custom(format!(
                    "more than {} entries in a language file",
                    self.max
                )));
            }
            let v: String = map.next_value()?;
            out.insert(k, v);
        }
        Ok(out)
    }
}

/// The language the game starts in, and always reads under the one selected
/// (`LanguageManager`'s `DEFAULT_LANGUAGE`).
pub const DEFAULT_CODE: &str = "en_us";

/// A language a pack offers (`LanguageInfo`): its name and region in its own words, and
/// whether its text runs right to left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageInfo {
    pub region: String,
    pub name: String,
    pub bidirectional: bool,
}

impl LanguageInfo {
    /// English (US), the only language the game knows before it has read any pack.
    pub fn english() -> LanguageInfo {
        LanguageInfo {
            region: "US".into(),
            name: "English".into(),
            bidirectional: false,
        }
    }

    /// How the Language list names it: "name (region)" (`LanguageInfo.toComponent`).
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.region)
    }
}

/// A pack's `language` section (`LanguageMetadataSection.CODEC`): an object of language
/// codes (1 to 16 UTF-16 units) to objects with a non-empty `region` and `name` (both
/// strings, nothing else) and `bidirectional` (a boolean; missing or null: false).
/// Anything else in the section refuses all of it (`getOrThrow`), as the game then
/// skips the pack's languages with a warning. Sorted by code.
pub fn parse_section(section: &serde_json::Value) -> Option<Vec<(String, LanguageInfo)>> {
    use serde_json::Value;
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    let mut out: Vec<(String, LanguageInfo)> = Vec::new();
    for (code, info) in section.as_object()? {
        if !(1..=16).contains(&code.encode_utf16().count()) {
            return None;
        }
        let info = info.as_object()?;
        let bidirectional = match info.get("bidirectional") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return None,
        };
        out.push((
            code.clone(),
            LanguageInfo {
                region: text(info.get("region"))?,
                name: text(info.get("name"))?,
                bidirectional,
            },
        ));
    }
    out.sort_by(|a, b| java_order(&a.0, &b.0));
    Some(out)
}

/// Strings in Java's order (`String.compareTo`: by UTF-16 unit), as the game's sorted
/// maps keep language codes.
fn java_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The languages the packs offer, by code in the order the Language list shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Languages(Vec<(String, LanguageInfo)>);

impl Default for Languages {
    /// English (US) alone: what the game knows before it reads the packs.
    fn default() -> Languages {
        Languages(vec![(DEFAULT_CODE.to_owned(), LanguageInfo::english())])
    }
}

impl Languages {
    /// Every pack's `language` section, the lowest pack first: a code a lower pack has
    /// named keeps that name (`LanguageManager.extractLanguages`, `putIfAbsent` over
    /// `listPacks`), so a resource pack adds languages but renames none of the game's. A
    /// pack whose section is refused adds none. Sorted by code (`getLanguages`, a
    /// `TreeMap`); English is listed only where a pack lists it, as in the game.
    pub fn of(resources: &Resources) -> Languages {
        let mut out: Vec<(String, LanguageInfo)> = Vec::new();
        for pack in resources.packs() {
            let Some(section) = pack.metadata().get("language") else {
                continue;
            };
            let Some(entries) = parse_section(section) else {
                eprintln!(
                    "[ruthenium] {}: its language section can't be read; its languages are left out",
                    pack.name()
                );
                continue;
            };
            for (code, info) in entries {
                if !out.iter().any(|(c, _)| *c == code) {
                    out.push((code, info));
                }
            }
        }
        out.sort_by(|a, b| java_order(&a.0, &b.0));
        Languages(out)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &LanguageInfo)> {
        self.0.iter().map(|(c, i)| (c.as_str(), i))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, code: &str) -> Option<&LanguageInfo> {
        self.0.iter().find(|(c, _)| c == code).map(|(_, i)| i)
    }

    /// Where `code` is in the list.
    pub fn position(&self, code: &str) -> Option<usize> {
        self.0.iter().position(|(c, _)| c == code)
    }

    /// What the game reads with `selected` chosen (`onResourceManagerReload`): English,
    /// then the selected language over it when a pack offers it (else English alone); and
    /// whether text runs right to left (the selected language's, else English's).
    pub fn stack<'a>(&self, selected: &'a str) -> (Vec<&'a str>, bool) {
        if selected != DEFAULT_CODE
            && let Some(info) = self.get(selected)
        {
            return (vec![DEFAULT_CODE, selected], info.bidirectional);
        }
        (vec![DEFAULT_CODE], false)
    }
}

/// Why the game's language could not be read: `ClientLanguage.loadFrom` throws, and the
/// game keeps the language it had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// No pack has a file of this language in any namespace (`EmptyTranslationsException`:
    /// the game says so on an error screen).
    Missing(String),
    /// A file is no language file (not an object, or a value that is not a string,
    /// number or boolean): the game gives up the whole load.
    Broken(String),
    /// The load was given up.
    Cancelled,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Missing(code) => write!(f, "no pack has translations for {code}"),
            LoadError::Broken(why) => f.write_str(why),
            LoadError::Cancelled => f.write_str("the load was cancelled"),
        }
    }
}

/// How much the packs at the top of a stack (a server's) may add to the language: the
/// first such pack's place in the stack, and at most this many bytes of files and new
/// entries over all of them. A file past the bytes is left out; entries past the count
/// are not added (those already there still change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cap {
    pub first: usize,
    pub max_bytes: usize,
    pub max_entries: usize,
}

/// The order Java's `HashMap<String, _>` gives `keys` (put in this order) when it is
/// iterated: by bucket, the hash spread as `HashMap.hash` spreads it, in a table of 16
/// doubled whenever it is more than three quarters full; a bucket in the order its keys
/// were put. The game reads a language's files namespace by namespace in this order
/// (`MultiPackResourceManager.getNamespaces`), so where two namespaces' files say the
/// same key, the later one in it wins.
pub fn java_hash_order<'a>(keys: &[&'a str]) -> Vec<&'a str> {
    let mut cap = 16usize;
    while keys.len() > cap / 4 * 3 {
        cap *= 2;
    }
    let bucket = |s: &str| {
        let h = s
            .encode_utf16()
            .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
        let spread = (h ^ ((h as u32) >> 16) as i32) as u32;
        spread as usize & (cap - 1)
    };
    let mut out = keys.to_vec();
    out.sort_by_key(|k| bucket(k));
    out
}

/// The namespaces of a stack in the order the game reads a language's files in: put
/// pack by pack, lowest first (each pack's own in its set's order), then iterated as
/// [`java_hash_order`].
fn namespace_order(resources: &Resources) -> Vec<&str> {
    let mut put: Vec<&str> = Vec::new();
    for pack in resources.packs() {
        let own: Vec<&str> = pack
            .namespaces()
            .iter()
            .map(String::as_str)
            .filter(|ns| *ns != "." && *ns != "..")
            .collect();
        for ns in java_hash_order(&own) {
            if !put.contains(&ns) {
                put.push(ns);
            }
        }
    }
    java_hash_order(&put)
}

/// The game's language: each language of `stack` in turn (English first), every
/// namespace's `lang/<code>.json` of every pack, lowest first, each over what came
/// before; then `deprecated` (the game's own `deprecated.json`) applied
/// (`ClientLanguage.loadFrom`). Texts' `%d` and `%f` formats become `%s`
/// (`Language.loadFromJson`). `cap` bounds what a server's packs add.
pub fn load(
    resources: &Resources,
    stack: &[&str],
    deprecated: Option<&Deprecated>,
    cap: Option<Cap>,
) -> Result<HashMap<String, String>, LoadError> {
    let namespaces = namespace_order(resources);
    let mut out = HashMap::new();
    let (mut bytes, mut added, mut full) = (0usize, 0usize, false);
    for code in stack {
        let path = format!("lang/{code}.json");
        let mut any = false;
        for ns in &namespaces {
            let Some(id) = crate::Id::new(ns, &path) else {
                continue;
            };
            let files = resources.stack(&id);
            if resources.cancelled() {
                return Err(LoadError::Cancelled);
            }
            any |= !files.is_empty();
            for file in files {
                let capped = cap.filter(|c| {
                    resources
                        .packs()
                        .iter()
                        .position(|p| std::ptr::eq(p, file.pack()))
                        .is_some_and(|i| i >= c.first)
                });
                let result = match capped {
                    Some(_) if full => continue,
                    Some(c) => {
                        let mut taken = added;
                        let r = merge_file(
                            &file,
                            Some(c.max_bytes.saturating_sub(bytes)),
                            c.max_entries,
                            &mut taken,
                            &mut out,
                        );
                        added = taken;
                        r
                    }
                    None => merge_file(&file, None, usize::MAX, &mut 0, &mut out),
                };
                match result {
                    Ok(n) if capped.is_some() => {
                        bytes = bytes.saturating_add(n);
                        full = bytes >= cap.map_or(usize::MAX, |c| c.max_bytes);
                    }
                    Ok(_) => {}
                    Err(Merge::TooLarge) => eprintln!(
                        "[server packs] {}: {ns}:{path} is past {} MiB of language; left out",
                        file.pack().name(),
                        cap.map_or(0, |c| c.max_bytes >> 20)
                    ),
                    Err(Merge::Broken(why)) => {
                        return Err(LoadError::Broken(format!(
                            "{}: {ns}:{path}: {why}",
                            file.pack().name()
                        )));
                    }
                }
            }
        }
        if !any {
            return Err(LoadError::Missing((*code).to_owned()));
        }
    }
    if let Some(d) = deprecated {
        d.apply(&mut out);
    }
    Ok(out)
}

impl Deprecated {
    /// The game's own (the lowest pack's `lang/deprecated.json`: the game reads it from
    /// its jar, not from resource packs); none where it can't be read.
    pub fn of_game(resources: &crate::Resources) -> Option<Deprecated> {
        let id = crate::Id::minecraft("lang/deprecated.json")?;
        let stack = resources.stack(&id);
        let file = stack.first()?;
        match file.text().and_then(|t| Deprecated::parse(&t)) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("[ruthenium] lang/deprecated.json: {e}");
                None
            }
        }
    }
}

/// Why a file added nothing.
enum Merge {
    /// Past the bytes it may have.
    TooLarge,
    Broken(String),
}

/// Puts a language file's entries in `out` (see [`merge_strings`]), each value as
/// `GsonHelper.convertToString` reads it and with its formats mended
/// ([`mend_formats`]); anything but a string, number or boolean breaks the file.
fn merge_file(
    file: &Resource<'_>,
    max_bytes: Option<usize>,
    max_added: usize,
    added: &mut usize,
    out: &mut HashMap<String, String>,
) -> Result<usize, Merge> {
    let text = file.text().map_err(Merge::Broken)?;
    let len = text.len();
    if max_bytes.is_some_and(|m| len > m) {
        return Err(Merge::TooLarge);
    }
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let mut de = serde_json::Deserializer::from_str(text);
    let mut entries: Vec<(String, String)> = Vec::new();
    StrictSeed { out: &mut entries }
        .deserialize(&mut de)
        .and_then(|()| de.end())
        .map_err(|e| Merge::Broken(e.to_string()))?;
    for (k, v) in entries {
        let v = mend_formats(&v).into_owned();
        if let Some(slot) = out.get_mut(&k) {
            *slot = v;
        } else if *added < max_added {
            out.insert(k, v);
            *added += 1;
        }
    }
    Ok(len)
}

/// `%d` and `%f` formats (with an argument index, widths and precisions) as `%s`, the
/// index kept: the game's texts format everything as `%s` (`Language`'s
/// `UNSUPPORTED_FORMAT_PATTERN`, `%(\d+\$)?[\d.]*[df]`).
pub fn mend_formats(text: &str) -> std::borrow::Cow<'_, str> {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    if !text.contains('%') {
        return std::borrow::Cow::Borrowed(text);
    }
    PATTERN
        .get_or_init(|| regex::Regex::new(r"%([0-9]+\$)?[0-9.]*[df]").expect("a valid pattern"))
        .replace_all(text, "%${1}s")
}

/// A language file's entries in order, each value as text (a string; a number or
/// boolean as its JSON text): anything else is an error.
struct StrictSeed<'a> {
    out: &'a mut Vec<(String, String)>,
}

impl<'de> DeserializeSeed<'de> for StrictSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictSeed<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((k, v)) = map.next_entry::<String, Primitive>()? {
            match v.0 {
                Some(v) => self.out.push((k, v)),
                None => {
                    return Err(serde::de::Error::custom(format!(
                        "expected {k} to be a string"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// A JSON value as `JsonElement.getAsString` reads a primitive (`None`: not one): a
/// number as it is written (with `serde_json`'s `arbitrary_precision`, which other crates
/// turn on), else as Rust writes it.
struct Primitive(Option<String>);

impl<'de> Deserialize<'de> for Primitive {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde_json::Value;
        Ok(Primitive(match Value::deserialize(deserializer)? {
            Value::String(s) => Some(s),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::Null | Value::Array(_) | Value::Object(_) => None,
        }))
    }
}

/// `deprecated.json` read in order: `removed`, a list of keys, and `renamed`, an
/// object of old keys to new ones (anything else in either is passed over).
struct DeprecatedSeed;

impl<'de> DeserializeSeed<'de> for DeprecatedSeed {
    type Value = Deprecated;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Deprecated, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for DeprecatedSeed {
    type Value = Deprecated;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Deprecated, A::Error> {
        use serde_json::Value;
        let mut d = Deprecated::default();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "removed" => {
                    if let Value::Array(keys) = map.next_value::<Value>()? {
                        d.removed = keys
                            .into_iter()
                            .filter_map(|k| match k {
                                Value::String(s) => Some(s),
                                _ => None,
                            })
                            .collect();
                    }
                }
                "renamed" => d.renamed = map.next_value::<Pairs>()?.0,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(d)
    }
}

/// An object's string entries, in order.
struct Pairs(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Pairs, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Pairs;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Pairs, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, serde_json::Value>()? {
                    if let serde_json::Value::String(v) = v {
                        out.push((k, v));
                    }
                }
                Ok(Pairs(out))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Pairs, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Pairs(Vec::new()))
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[cfg(test)]
mod deprecated_tests {
    use super::*;

    #[test]
    fn old_keys_are_removed_and_renamed() {
        let d = Deprecated::parse(
            r#"{"removed": ["gone"], "renamed": {"old": "new", "missing": "stale"}}"#,
        )
        .unwrap();
        let mut lang: HashMap<String, String> = [
            ("gone", "x"),
            ("old", "said"),
            ("stale", "left over"),
            ("kept", "as it was"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        d.apply(&mut lang);
        let mut entries: Vec<(&str, &str)> =
            lang.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        entries.sort_unstable();
        // The new key says what the old one did; a new key whose old one is missing
        // says nothing.
        assert_eq!(entries, [("kept", "as it was"), ("new", "said")]);
        // A file without either list changes nothing; one that is no object is refused.
        assert_eq!(Deprecated::parse("{}").unwrap(), Deprecated::default());
        assert!(Deprecated::parse("[]").is_err());
    }
}

#[cfg(test)]
#[path = "lang_golden.rs"]
#[allow(clippy::type_complexity)]
mod golden;

#[cfg(test)]
mod language_tests {
    use super::*;
    use crate::{Limits, Pack};

    /// The game's `deprecated.json`, from the imported game (`RUTHENIUM_GAME_DIR`).
    /// A relative directory is from the workspace's root (where cargo is run); one that is
    /// set but can't be opened fails the test rather than skipping it.
    fn game() -> Option<Resources> {
        let mut dir = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
        if dir.is_relative() {
            dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(dir);
        }
        let pack = Pack::vanilla(
            &dir.join("versions/26.3/client.jar"),
            &dir.join("assets/indexes/34.json"),
            &dir.join("assets/objects"),
        )
        .unwrap_or_else(|e| panic!("the game in {}: {e}", dir.display()));
        Some(Resources::new(vec![pack]))
    }

    /// Made-up pack folders, lowest first, opened as the player's packs are.
    fn packs(specs: &[&[&str]]) -> (tempfile::TempDir, Resources) {
        let tmp = tempfile::tempdir().unwrap();
        let mut packs = Vec::new();
        for (i, spec) in specs.iter().enumerate() {
            let dir = tmp.path().join(format!("p{i}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("pack.mcmeta"), spec[0]).unwrap();
            for pair in spec[1..].chunks(2) {
                let file = dir.join("assets").join(pair[0]);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, pair[1]).unwrap();
            }
            let limits = Limits::local();
            packs.push(Pack::open_local(&dir, &limits, Default::default()).unwrap());
        }
        (tmp, Resources::new(packs))
    }

    fn listed(l: &Languages) -> Vec<(String, String, String, bool)> {
        l.iter()
            .map(|(c, i)| (c.into(), i.region.clone(), i.name.clone(), i.bidirectional))
            .collect()
    }

    fn owned(l: &[(&str, &str, &str, bool)]) -> Vec<(String, String, String, bool)> {
        l.iter()
            .map(|&(c, r, n, b)| (c.into(), r.into(), n.into(), b))
            .collect()
    }

    /// `language` sections read as `LanguageMetadataSection.CODEC` reads them.
    #[test]
    fn sections_read_as_the_game_reads_them() {
        for &(json, want) in golden::SECTIONS {
            let v: serde_json::Value = serde_json::from_str(json).unwrap();
            let got = parse_section(&v).map(|l| listed(&Languages(l)));
            assert_eq!(got, want.map(owned), "{json}");
        }
    }

    /// The list and the translations of made-up packs, as `LanguageManager` and
    /// `ClientLanguage.loadFrom` make them.
    #[test]
    fn stacks_read_as_the_game_reads_them() {
        let deprecated = game().and_then(|g| Deprecated::of_game(&g));
        for (n, case) in golden::STACKS.iter().enumerate() {
            let deprecates = case
                .packs
                .iter()
                .flat_map(|p| p.iter())
                .any(|f| f.contains("use_lodestone"));
            if deprecates && deprecated.is_none() {
                eprintln!(
                    "case {n}: RUTHENIUM_GAME_DIR not set (the game's deprecated keys); skipped"
                );
                continue;
            }
            let (_tmp, res) = packs(case.packs);
            let list = Languages::of(&res);
            assert_eq!(listed(&list), owned(case.languages), "case {n}");
            let (stack, rtl) = list.stack(case.selected);
            let got = load(&res, &stack, deprecated.as_ref(), None);
            match case.read {
                Ok((want_rtl, want)) => {
                    let mut got: Vec<(String, String)> = got
                        .unwrap_or_else(|e| panic!("case {n}: {e}"))
                        .into_iter()
                        .collect();
                    got.sort();
                    let want: Vec<(String, String)> =
                        want.iter().map(|&(k, v)| (k.into(), v.into())).collect();
                    assert_eq!(got, want, "case {n}");
                    assert_eq!(rtl, want_rtl, "case {n}");
                }
                Err(why) => {
                    let e = got.expect_err(&format!("case {n}"));
                    let kind = if matches!(e, LoadError::Missing(_)) {
                        "EMPTY"
                    } else {
                        "FAIL"
                    };
                    assert_eq!(kind, why, "case {n}: {e}");
                }
            }
        }
    }

    fn sha(map: &HashMap<String, String>) -> String {
        use sha2::Digest;
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort_by(|a, b| java_order(a, b));
        let mut d = sha2::Sha256::new();
        for k in keys {
            d.update(k.as_bytes());
            d.update([0]);
            d.update(map[k].as_bytes());
            d.update(b"\n");
        }
        d.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The game's own pack: its list, and each language as the game reads it (a sample
    /// of the scripts and the languages that differ most).
    #[test]
    fn the_games_languages_read_as_the_game_reads_them() {
        let Some(res) = game() else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        let list = Languages::of(&res);
        let mut d = <sha2::Sha256 as sha2::Digest>::new();
        for (code, i) in list.iter() {
            let line = format!("{code}\0{}\0{}\0{}\n", i.region, i.name, i.bidirectional);
            sha2::Digest::update(&mut d, line.as_bytes());
        }
        let hash: String = sha2::Digest::finalize(d)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!((list.len(), hash.as_str()), golden::GAME_LIST);
        let deprecated = Deprecated::of_game(&res);
        let sample = [
            "en_us", "de_de", "fr_fr", "ja_jp", "ru_ru", "zh_cn", "zh_tw", "zh_hk", "ar_sa",
            "he_il", "lzh", "en_pt", "ko_kr", "uk_ua", "th_th",
        ];
        for &(code, want_rtl, count, want) in golden::GAME_READ {
            if !sample.contains(&code) {
                continue;
            }
            let (stack, rtl) = list.stack(code);
            let map = load(&res, &stack, deprecated.as_ref(), None).unwrap();
            assert_eq!(
                (rtl, map.len(), sha(&map).as_str()),
                (want_rtl, count, want),
                "{code}"
            );
        }
    }

    /// The game's hash order of namespaces: the first case's six namespaces put by one
    /// pack leave `mod` last, as the golden's winner says.
    #[test]
    fn namespaces_follow_javas_hash_order() {
        let order = java_hash_order(&["minecraft", "aa", "zz", "mod", "b", "realms"]);
        assert_eq!(order.last(), Some(&"mod"));
        // Thirteen and more fill a table of 32.
        let many: Vec<String> = (1..=13).map(|i| format!("n{i}")).collect();
        let keys: Vec<&str> = many
            .iter()
            .map(String::as_str)
            .chain(["minecraft"])
            .collect();
        assert_eq!(java_hash_order(&keys).last(), Some(&"n13"));
    }

    /// Formats the game can't show become `%s`, keeping their argument's place.
    #[test]
    fn formats_are_mended() {
        assert_eq!(mend_formats("%d of %2$.1f"), "%s of %2$s");
        assert_eq!(mend_formats("100%"), "100%");
        assert!(matches!(
            mend_formats("plain"),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}
