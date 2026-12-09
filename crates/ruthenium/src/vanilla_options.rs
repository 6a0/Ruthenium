//! Vanilla's `options.txt` as `Options.load` reads it, for the options Ruthenium takes from it
//! once (see `crate::settings::SettingsFile::import_vanilla`).
//!
//! `Options.load` splits the lines into names and values, runs the data fixers over them
//! (here the ones that touch an option Ruthenium imports: `OptionsAmbientOcclusionFix`,
//! `OptionsFancyGraphicsToGraphicsModeFix`,
//! `OptionsAddTextBackgroundFix` and `OptionsGraphicsModeSplitFix`), then visits every option
//! in `processOptions`' order. An `OptionInstance`'s value is read as JSON by Gson's lenient
//! reader (`LenientJsonParser`) and decoded by the option's codec; a value the codec refuses,
//! or one its value set does not hold, leaves the option at its default. A value that is
//! not JSON at all throws, and the throw ends the whole reading: that option and every one
//! after it keep their defaults (`load` catches it once, around everything). The resource
//! pack lists are read by a strict reader and can end the reading the same way. Other
//! fields (`advancedItemTooltips`, the skin's parts) are `true` only when written exactly so.

use std::collections::HashMap;

use crate::controls::OptionsTxt;

/// A value as Gson's reader makes it (`JsonElement`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    /// A number, as written (`LazilyParsedNumber`).
    Number(String),
    String(String),
    /// An array or an object: no option Ruthenium imports takes one.
    Tree,
}

/// The reader failed (`MalformedJsonException`, an early end, a list that is not one):
/// vanilla stops reading the file there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stop;

/// Gson's `JsonReader` over one value.
struct Reader {
    s: Vec<char>,
    pos: usize,
    lenient: bool,
}

/// `JsonReader.isLiteral`: whether `c` can be part of an unquoted word.
fn literal(c: char) -> bool {
    !matches!(
        c,
        '/' | '\\'
            | ';'
            | '#'
            | '='
            | '{'
            | '}'
            | '['
            | ']'
            | ':'
            | ','
            | ' '
            | '\t'
            | '\u{c}'
            | '\r'
            | '\n'
    )
}

impl Reader {
    fn new(s: &str, lenient: bool) -> Reader {
        let mut s: Vec<char> = s.chars().collect();
        // (`fillBuffer` drops a byte order mark at the very start.)
        if s.first() == Some(&'\u{feff}') {
            s.remove(0);
        }
        Reader { s, pos: 0, lenient }
    }

    fn at(&self, i: usize) -> Option<char> {
        self.s.get(i).copied()
    }

    /// `nextNonWhitespace`: the next character that is not whitespace, after comments
    /// (lenient only: a strict reader fails at one); None at the end.
    fn next_non_whitespace(&mut self) -> Result<Option<char>, Stop> {
        loop {
            let Some(c) = self.at(self.pos) else {
                return Ok(None);
            };
            match c {
                ' ' | '\t' | '\n' | '\r' => self.pos += 1,
                '/' if matches!(self.at(self.pos + 1), Some('*' | '/')) => {
                    if !self.lenient {
                        return Err(Stop);
                    }
                    if self.at(self.pos + 1) == Some('*') {
                        let rest = &self.s[self.pos + 2..];
                        let end = rest.windows(2).position(|w| w == ['*', '/']).ok_or(Stop)?;
                        self.pos += 2 + end + 2;
                    } else {
                        self.skip_line();
                    }
                }
                '#' => {
                    if !self.lenient {
                        return Err(Stop);
                    }
                    self.skip_line();
                }
                c => return Ok(Some(c)),
            }
        }
    }

    /// `skipToEndOfLine`.
    fn skip_line(&mut self) {
        while let Some(c) = self.at(self.pos) {
            self.pos += 1;
            if c == '\n' || c == '\r' {
                break;
            }
        }
    }

    /// The value starting at `c` (already peeked, not consumed).
    fn value(&mut self, c: char) -> Result<Json, Stop> {
        match c {
            '"' => self.quoted('"').map(Json::String),
            '\'' if self.lenient => self.quoted('\'').map(Json::String),
            '[' => {
                self.pos += 1;
                self.array()
            }
            '{' => {
                self.pos += 1;
                self.object()
            }
            _ => {
                if let Some(k) = self.keyword() {
                    return Ok(k);
                }
                if let Some(n) = self.number() {
                    return Ok(Json::Number(n));
                }
                if !literal(c) || !self.lenient {
                    return Err(Stop);
                }
                let start = self.pos;
                while self.at(self.pos).is_some_and(literal) {
                    self.pos += 1;
                }
                Ok(Json::String(self.s[start..self.pos].iter().collect()))
            }
        }
    }

    /// `peekKeyword`: true, false or null, each letter in either case, not followed by a
    /// letter of a word.
    fn keyword(&mut self) -> Option<Json> {
        for (word, value) in [
            ("true", Json::Bool(true)),
            ("false", Json::Bool(false)),
            ("null", Json::Null),
        ] {
            let n = word.len();
            let matches = word.chars().enumerate().all(|(i, w)| {
                self.at(self.pos + i)
                    .is_some_and(|c| c.to_ascii_lowercase() == w && c.is_ascii())
            });
            if matches && !self.at(self.pos + n).is_some_and(literal) {
                self.pos += n;
                return Some(value);
            }
        }
        None
    }

    /// `peekNumber`: JSON's number, with no leading zeros, ended by a character that is
    /// not part of a word; its text.
    fn number(&mut self) -> Option<String> {
        #[derive(PartialEq, Clone, Copy)]
        enum Last {
            None,
            Sign,
            Digit,
            Decimal,
            Fraction,
            ExpE,
            ExpSign,
            ExpDigit,
        }
        let mut last = Last::None;
        let mut i = self.pos;
        let mut zero_first = false;
        while let Some(c) = self.at(i) {
            match c {
                '-' if last == Last::None => last = Last::Sign,
                '-' | '+' if last == Last::ExpE => last = Last::ExpSign,
                '-' | '+' => return None,
                'e' | 'E' if matches!(last, Last::Digit | Last::Fraction) => last = Last::ExpE,
                'e' | 'E' => return None,
                '.' if last == Last::Digit => last = Last::Decimal,
                '.' => return None,
                '0'..='9' => match last {
                    Last::None | Last::Sign => {
                        zero_first = c == '0';
                        last = Last::Digit;
                    }
                    // A leading zero (it could be octal).
                    Last::Digit if zero_first => return None,
                    Last::Digit => {}
                    Last::Decimal => last = Last::Fraction,
                    Last::ExpE | Last::ExpSign => last = Last::ExpDigit,
                    Last::Fraction | Last::ExpDigit => {}
                },
                c if literal(c) => return None,
                _ => break,
            }
            i += 1;
        }
        if matches!(last, Last::Digit | Last::Fraction | Last::ExpDigit) {
            let text = self.s[self.pos..i].iter().collect();
            self.pos = i;
            Some(text)
        } else {
            None
        }
    }

    /// A quoted string (`nextQuotedValue`), from its opening quote.
    fn quoted(&mut self, quote: char) -> Result<String, Stop> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = self.at(self.pos).ok_or(Stop)?;
            self.pos += 1;
            if c == quote {
                return Ok(out);
            }
            if c == '\\' {
                let e = self.at(self.pos).ok_or(Stop)?;
                self.pos += 1;
                out.push(match e {
                    'u' => {
                        let hex: String = self
                            .s
                            .get(self.pos..self.pos + 4)
                            .ok_or(Stop)?
                            .iter()
                            .collect();
                        self.pos += 4;
                        let v = u32::from_str_radix(&hex, 16).map_err(|_| Stop)?;
                        if hex.chars().any(|c| !c.is_ascii_hexdigit()) {
                            return Err(Stop);
                        }
                        char::from_u32(v).unwrap_or('\u{fffd}')
                    }
                    't' => '\t',
                    'b' => '\u{8}',
                    'n' => '\n',
                    'r' => '\r',
                    'f' => '\u{c}',
                    '\n' if self.lenient => '\n',
                    '\'' | '"' | '\\' | '/' => e,
                    _ => return Err(Stop),
                });
            } else if (c as u32) < 0x20 && !self.lenient {
                return Err(Stop);
            } else {
                out.push(c);
            }
        }
    }

    /// An array's elements, after its `[`; leniently an empty element is a null and
    /// `;` separates as `,` does.
    fn array(&mut self) -> Result<Json, Stop> {
        let mut first = true;
        loop {
            if !first {
                match self.next_non_whitespace()?.ok_or(Stop)? {
                    ']' => {
                        self.pos += 1;
                        return Ok(Json::Tree);
                    }
                    ';' if self.lenient => self.pos += 1,
                    ',' => self.pos += 1,
                    _ => return Err(Stop),
                }
            }
            let c = self.next_non_whitespace()?.ok_or(Stop)?;
            match c {
                ']' if first => {
                    self.pos += 1;
                    return Ok(Json::Tree);
                }
                ']' | ';' | ',' => {
                    if !self.lenient {
                        return Err(Stop);
                    }
                }
                c => {
                    self.value(c)?;
                }
            }
            first = false;
        }
    }

    /// An object's members, after its `{`.
    fn object(&mut self) -> Result<Json, Stop> {
        let mut first = true;
        loop {
            let c = self.next_non_whitespace()?.ok_or(Stop)?;
            if c == '}' && first {
                self.pos += 1;
                return Ok(Json::Tree);
            }
            if !first {
                match c {
                    '}' => {
                        self.pos += 1;
                        return Ok(Json::Tree);
                    }
                    ';' if self.lenient => self.pos += 1,
                    ',' => self.pos += 1,
                    _ => return Err(Stop),
                }
            }
            first = false;
            // The name.
            match self.next_non_whitespace()?.ok_or(Stop)? {
                '"' => {
                    self.quoted('"')?;
                }
                '\'' if self.lenient => {
                    self.quoted('\'')?;
                }
                c if self.lenient && literal(c) => {
                    while self.at(self.pos).is_some_and(literal) {
                        self.pos += 1;
                    }
                }
                _ => return Err(Stop),
            }
            match self.next_non_whitespace()?.ok_or(Stop)? {
                ':' => self.pos += 1,
                '=' if self.lenient => {
                    self.pos += 1;
                    if self.at(self.pos) == Some('>') {
                        self.pos += 1;
                    }
                }
                _ => return Err(Stop),
            }
            let c = self.next_non_whitespace()?.ok_or(Stop)?;
            self.value(c)?;
        }
    }
}

/// `LenientJsonParser.parse` (`JsonParser.parseString`): one value, read leniently, then
/// nothing but whitespace (that check is strict). Nothing at all is a null.
pub(crate) fn lenient_json(text: &str) -> Result<Json, Stop> {
    let mut r = Reader::new(text, true);
    let Some(c) = r.next_non_whitespace()? else {
        return Ok(Json::Null);
    };
    let v = r.value(c)?;
    // (A null is not checked for more.)
    if v == Json::Null {
        return Ok(v);
    }
    r.lenient = false;
    match r.next_non_whitespace()? {
        None => Ok(v),
        Some(_) => Err(Stop),
    }
}

/// `Options.readListOfStrings` (`GsonHelper.fromNullableJson`, a strict reader): null, or an
/// array of strings, numbers, booleans and nulls; anything else fails. What follows the
/// value is not looked at.
fn string_list(text: &str) -> Result<(), Stop> {
    let mut r = Reader::new(text, false);
    let c = r.next_non_whitespace()?.ok_or(Stop)?;
    if c != '[' {
        return match r.value(c)? {
            Json::Null => Ok(()),
            _ => Err(Stop),
        };
    }
    r.pos += 1;
    let mut first = true;
    loop {
        if !first {
            match r.next_non_whitespace()?.ok_or(Stop)? {
                ']' => return Ok(()),
                ',' => r.pos += 1,
                _ => return Err(Stop),
            }
        }
        let c = r.next_non_whitespace()?.ok_or(Stop)?;
        if c == ']' && first {
            return Ok(());
        }
        match r.value(c)? {
            Json::Tree => return Err(Stop),
            _ => first = false,
        }
    }
}

/// How `processOptions` reads a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// An `OptionInstance`: JSON, which can end the reading.
    Json,
    /// A list of resource packs: strict JSON, which can end the reading.
    List,
    /// Anything else: plain text, which cannot.
    Plain,
}

/// Every field `processOptions` visits before the key bindings, in its order
/// (`processDumpedOptions` first).
const FIELDS: &[(&str, Field)] = {
    use Field::{Json as J, List as L, Plain as P};
    &[
        ("ao", J),
        ("biomeBlendRadius", J),
        ("chunkSectionFadeInTime", J),
        ("cutoutLeaves", J),
        ("enableVsync", J),
        ("entityDistanceScaling", J),
        ("entityShadows", J),
        ("forceUnicodeFont", J),
        ("japaneseGlyphVariants", J),
        ("fov", J),
        ("fovEffectScale", J),
        ("darknessEffectScale", J),
        ("glintSpeed", J),
        ("glintStrength", J),
        ("preferredGraphicsBackend", J),
        ("graphicsPreset", J),
        ("prioritizeChunkUpdates", J),
        ("fullscreen", J),
        ("exclusiveFullscreen", J),
        ("macFullscreenMenuVisibility", J),
        ("gamma", J),
        ("guiScale", J),
        ("debugGuiScale", J),
        ("maxAnisotropyBit", J),
        ("textureFiltering", J),
        ("maxFps", J),
        ("improvedTransparency", J),
        ("inactivityFpsLimit", J),
        ("mipmapLevels", J),
        ("narrator", J),
        ("particles", J),
        ("reducedDebugInfo", J),
        ("renderClouds", J),
        ("cloudRange", J),
        ("renderDistance", J),
        ("simulationDistance", J),
        ("screenEffectScale", J),
        ("soundDevice", J),
        ("vignette", J),
        ("weatherRadius", J),
        ("autoJump", J),
        ("rotateWithMinecart", J),
        ("operatorItemsTab", J),
        ("autoSuggestions", J),
        ("chatColors", J),
        ("chatLinks", J),
        ("chatLinksPrompt", J),
        ("discrete_mouse_scroll", J),
        ("invertXMouse", J),
        ("invertYMouse", J),
        ("realmsNotifications", J),
        ("showSubtitles", J),
        ("directionalAudio", J),
        ("bobView", J),
        ("toggleCrouch", J),
        ("toggleSprint", J),
        ("toggleAttack", J),
        ("toggleUse", J),
        ("sprintWindow", J),
        ("darkMojangStudiosBackground", J),
        ("hideLightningFlashes", J),
        ("hideSplashTexts", J),
        ("mouseSensitivity", J),
        ("damageTiltStrength", J),
        ("highContrast", J),
        ("highContrastBlockOutline", J),
        ("narratorHotkey", J),
        ("resourcePacks", L),
        ("incompatibleResourcePacks", L),
        ("lastServer", P),
        ("lang", P),
        ("chatVisibility", J),
        ("chatOpacity", J),
        ("chatLineSpacing", J),
        ("textBackgroundOpacity", J),
        ("backgroundForChatOnly", J),
        ("hideServerAddress", P),
        ("advancedItemTooltips", P),
        ("pauseOnLostFocus", P),
        ("overrideWidth", P),
        ("overrideHeight", P),
        ("chatHeightFocused", J),
        ("chatDelay", J),
        ("chatHeightUnfocused", J),
        ("chatScale", J),
        ("chatWidth", J),
        ("notificationDisplayTime", J),
        ("useNativeTransport", P),
        ("mainHand", J),
        ("attackIndicator", J),
        ("tutorialStep", P),
        ("mouseWheelSensitivity", J),
        ("allowCursorChanges", J),
        ("quitShortcuts", J),
        ("ctrlClickEmulatesRightClick", J),
        ("glDebugVerbosity", P),
        ("skipMultiplayerWarning", P),
        ("hideMatchedNames", J),
        ("joinedFirstServer", P),
        ("syncChunkWrites", P),
        ("showAutosaveIndicator", J),
        ("allowServerListing", J),
        ("inGameNotification", J),
        ("sharePresence", J),
        ("onlyShowSecureChat", J),
        ("saveChatDrafts", J),
        ("panoramaScrollSpeed", J),
        ("telemetryOptInExtra", J),
        ("onboardAccessibility", P),
        ("menuBackgroundBlurriness", J),
        ("startedCleanly", P),
        ("musicToast", J),
        ("musicFrequency", J),
    ]
};

/// The sound categories' sliders, read after the key bindings (`SoundSource`'s order).
const SOUND_FIELDS: [&str; 11] = [
    "soundCategory_master",
    "soundCategory_music",
    "soundCategory_record",
    "soundCategory_weather",
    "soundCategory_block",
    "soundCategory_hostile",
    "soundCategory_neutral",
    "soundCategory_player",
    "soundCategory_ambient",
    "soundCategory_voice",
    "soundCategory_ui",
];

/// The skin's parts (`PlayerModelPart`, by bit), read last of all.
pub(crate) const MODEL_PARTS: [&str; 7] = [
    "cape",
    "jacket",
    "left_sleeve",
    "right_sleeve",
    "left_pants_leg",
    "right_pants_leg",
    "hat",
];

/// What reading a file left of it: each field's value as the codecs see it (after the
/// fixers), up to where a failure ended the reading.
#[derive(Debug, Default)]
pub(crate) struct VanillaOptions {
    values: HashMap<String, String>,
    /// The field the reading ended at, if it ended early.
    pub(crate) stopped_at: Option<String>,
}

/// `Integer.parseInt`.
fn java_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl VanillaOptions {
    pub(crate) fn read(text: &str) -> VanillaOptions {
        let file = OptionsTxt::parse(text);
        let mut values: HashMap<String, String> = file
            .entries()
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect();
        // `dataFix`: the file's version, 0 if it has none or it can't be read.
        let version = values.get("version").and_then(|v| java_int(v)).unwrap_or(0);
        fix(&mut values, version);
        let mut stopped_at = None;
        let sounds = SOUND_FIELDS.iter().map(|&n| (n, Field::Json));
        'fields: for (name, field) in FIELDS.iter().copied().chain(sounds) {
            let Some(value) = values.get(name) else {
                continue;
            };
            let failed = match field {
                Field::Json => lenient_json(if value.is_empty() { "\"\"" } else { value }).is_err(),
                Field::List => string_list(value).is_err(),
                Field::Plain => false,
            };
            if failed {
                stopped_at = Some(name.to_owned());
                break 'fields;
            }
        }
        if let Some(stop) = &stopped_at {
            // That field and every one after it keep their defaults.
            let order: Vec<&str> = FIELDS.iter().map(|f| f.0).chain(SOUND_FIELDS).collect();
            let at = order.iter().position(|n| n == stop).unwrap_or(0);
            for n in &order[at..] {
                values.remove(*n);
            }
            for part in MODEL_PARTS {
                values.remove(&format!("modelPart_{part}"));
            }
            values.retain(|n, _| !n.starts_with("key_"));
        }
        VanillaOptions { values, stopped_at }
    }

    /// A field's value as the file (and the fixers) wrote it, if it was read.
    pub(crate) fn raw(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// An `OptionInstance` field's value as JSON.
    fn json(&self, name: &str) -> Option<Json> {
        let v = self.raw(name)?;
        lenient_json(if v.is_empty() { "\"\"" } else { v }).ok()
    }

    /// A boolean option (`OptionInstance.createBoolean`, `Codec.BOOL`).
    pub(crate) fn boolean(&self, name: &str) -> Option<bool> {
        match self.json(name)? {
            Json::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// A plain boolean field (`FieldAccess.process(String, boolean)`): on only as `true`.
    pub(crate) fn plain_boolean(&self, name: &str) -> Option<bool> {
        self.raw(name).map(|v| v == "true")
    }

    /// A number (`JsonOps.getNumberValue`), as a double (`doubleValue`).
    fn double(&self, name: &str) -> Option<f64> {
        match self.json(name)? {
            Json::Number(n) => n.parse().ok(),
            _ => None,
        }
    }

    /// A number as an int (`intValue`).
    fn int(&self, name: &str) -> Option<i32> {
        match self.json(name)? {
            Json::Number(n) => Some(int_value(&n)),
            _ => None,
        }
    }

    /// `Codec.doubleRange(min, max)` (`Double.compareTo`: -0 is below 0, NaN above
    /// all).
    fn double_range(&self, name: &str, min: f64, max: f64) -> Option<f64> {
        self.double(name).filter(|v| in_range(*v, min, max))
    }

    /// `OptionInstance.UnitDouble`: 0 to 1, or a boolean as 1 or 0; then its value set.
    pub(crate) fn unit(&self, name: &str) -> Option<f64> {
        let v = self
            .double_range(name, 0.0, 1.0)
            .or_else(|| self.boolean(name).map(|b| if b { 1.0 } else { 0.0 }))?;
        Some(v)
    }

    /// `OptionInstance.IntRange(min, max)`: the codec takes one more than the maximum,
    /// which the value set then refuses for the default.
    pub(crate) fn int_range(&self, name: &str, min: i32, max: i32, default: i32) -> Option<i32> {
        let v = self
            .int(name)
            .filter(|v| (min..=max.saturating_add(1)).contains(v))?;
        Some(if (min..=max).contains(&v) { v } else { default })
    }

    /// A double option shown as steps of an int slider (`IntRange.xmap`): the codec's
    /// range, then `from` must land on a step, which `to` turns back.
    fn stepped(
        &self,
        name: &str,
        range: (f64, f64),
        steps: (i32, i32),
        from: impl Fn(f64) -> i32,
        to: impl Fn(i32) -> f64,
        default: f64,
    ) -> Option<f64> {
        let v = self.double_range(name, range.0, range.1)?;
        let step = from(v);
        Some(if (steps.0..=steps.1).contains(&step) {
            to(step)
        } else {
            default
        })
    }

    /// `fovEffectScale`: 0 to 1, held as the square of its slider's place
    /// (`UnitDouble.xmap(Mth::square, Math::sqrt)`), so it comes back as the square of its
    /// root.
    pub(crate) fn fov_effects(&self) -> Option<f64> {
        let v = self.double_range("fovEffectScale", 0.0, 1.0)?;
        let place = v.sqrt();
        Some(if (0.0..=1.0).contains(&place) {
            place * place
        } else {
            1.0
        })
    }

    /// `darknessEffectScale`: 0 to 1, read through `UnitDouble.xmap(Mth::square,
    /// Math::sqrt)` with the unit's own codec, so the file holds its slider's place and the
    /// value is the square of it (checked again as the square of its root).
    pub(crate) fn darkness_effects(&self) -> Option<f64> {
        let place = self.unit("darknessEffectScale")?;
        let root = (place * place).sqrt();
        Some(if (0.0..=1.0).contains(&root) {
            root * root
        } else {
            1.0
        })
    }

    /// `fov`: a double, (v - 70) / 40, turned into degrees, 30 to 110 (else 70).
    pub(crate) fn fov(&self) -> Option<i32> {
        let v = self.double("fov")?;
        let degrees = (v * 40.0 + 70.0) as i32;
        Some(if (30..=110).contains(&degrees) {
            degrees
        } else {
            70
        })
    }

    /// `maxFps`: 10 to 260 (260: unlimited), in steps of ten.
    pub(crate) fn max_fps(&self) -> Option<i32> {
        let v = self.int("maxFps").filter(|v| (10..=260).contains(v))?;
        Some(if (1..=26).contains(&(v / 10)) {
            v / 10 * 10
        } else {
            120
        })
    }

    /// `guiScale`: 0 (auto) or more; the window's largest scale caps it when it is used.
    pub(crate) fn gui_scale(&self) -> Option<i32> {
        self.int("guiScale").filter(|v| *v >= 0)
    }

    /// `chatDelay`: 0 to 6 seconds in tenths (else none).
    pub(crate) fn chat_delay(&self) -> Option<f64> {
        self.stepped(
            "chatDelay",
            (0.0, 6.0),
            (0, 60),
            |v| (v * 10.0) as i32,
            |i| f64::from(i) / 10.0,
            0.0,
        )
    }

    /// `entityDistanceScaling`: 0.5 to 5 in quarters (else 1).
    pub(crate) fn entity_distance(&self) -> Option<f64> {
        self.stepped(
            "entityDistanceScaling",
            (0.5, 5.0),
            (2, 20),
            |v| (v * 4.0) as i32,
            |i| f64::from(i) / 4.0,
            1.0,
        )
    }

    /// `chunkSectionFadeInTime`: 0 to 2 seconds in twentieths (else 0.75).
    pub(crate) fn chunk_fade(&self) -> Option<f64> {
        self.stepped(
            "chunkSectionFadeInTime",
            (0.0, 2.0),
            (0, 40),
            |v| (v * 20.0) as i32,
            |i| f64::from(i) / 20.0,
            0.75,
        )
    }

    /// `mouseWheelSensitivity`: 0.01 to 10 on a log scale, in hundredths of a power of
    /// ten (`logMouse`, `unlogMouse`; else 1).
    pub(crate) fn wheel_sensitivity(&self) -> Option<f64> {
        self.stepped(
            "mouseWheelSensitivity",
            (log_mouse(-200), log_mouse(100)),
            (-200, 100),
            unlog_mouse,
            log_mouse,
            log_mouse(0),
        )
    }

    /// An enum by its legacy number (`ByIdMap` with `WRAP`): an index into `count`.
    pub(crate) fn wrapped(&self, name: &str, count: i32) -> Option<usize> {
        self.int(name).map(|v| v.rem_euclid(count) as usize)
    }

    /// An enum by its name (`StringRepresentable.fromEnum`): the index of `names` it has.
    pub(crate) fn named(&self, name: &str, names: &[&str]) -> Option<usize> {
        match self.json(name)? {
            Json::String(s) => names.iter().position(|n| *n == s),
            _ => None,
        }
    }

    /// `renderClouds`: "false", "fast" or "true", or a boolean (true: fancy). The index
    /// into off, fast, fancy.
    pub(crate) fn clouds(&self) -> Option<usize> {
        self.named("renderClouds", &["false", "fast", "true"])
            .or_else(|| self.boolean("renderClouds").map(|b| if b { 2 } else { 0 }))
    }
}

/// `Double.compareTo` within `[min, max]`.
fn in_range(v: f64, min: f64, max: f64) -> bool {
    use std::cmp::Ordering::{Greater, Less};
    v.total_cmp(&min) != Less && v.total_cmp(&max) != Greater && !v.is_nan()
}

/// `Options.logMouse`.
pub(crate) fn log_mouse(i: i32) -> f64 {
    10f64.powf(f64::from(i) / 100.0)
}

/// The wheel slider's steps that vanilla's own `unlogMouse` reads as the step below
/// (`Math.log10` of `logMouse(i)` falls just short of `i / 100`): such a value goes down a
/// step each time the file is read. From `LOG_MOUSE` in the golden.
const UNLOG_LOWER: [i32; 32] = [
    -112, -111, -110, -109, -56, -55, -40, -30, -29, -28, -27, -23, -17, -14, -8, -7, -3, -1, 1, 5,
    7, 12, 13, 14, 16, 24, 29, 31, 41, 44, 57, 58,
];

/// `Options.unlogMouse`. Java's `log10` and Rust's differ in the last place here and
/// there; the values that matter (the steps vanilla writes) are taken as Java takes them.
pub(crate) fn unlog_mouse(v: f64) -> i32 {
    let i = (v.log10() * 100.0).floor() as i32;
    for step in [i - 1, i, i + 1] {
        if (-200..=100).contains(&step) && log_mouse(step).to_bits() == v.to_bits() {
            return step - i32::from(UNLOG_LOWER.contains(&step));
        }
    }
    i
}

/// `LazilyParsedNumber.intValue`: an int if it is one, else the long's low bits, else
/// the exact value's integer part's low 32 bits (`BigDecimal.intValue`).
fn int_value(n: &str) -> i32 {
    if let Some(v) = java_int(n) {
        return v;
    }
    if let Ok(v) = n.parse::<i64>()
        && !n.starts_with('+')
    {
        return v as i32;
    }
    // Digits and where the point goes.
    let (negative, rest) = match n.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, n),
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(i) => (&rest[..i], rest[i + 1..].parse::<i64>().unwrap_or(0)),
        None => (rest, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes())
        .map(|b| b - b'0')
        .collect();
    // The integer part has this many of the digits (and zeros after them if more).
    let point = whole.len() as i64 + exponent;
    let mut low: u32 = 0;
    let mut i = 0i64;
    while i < point.min(100_000) {
        let d = digits.get(i as usize).copied().unwrap_or(0);
        low = low.wrapping_mul(10).wrapping_add(u32::from(d));
        i += 1;
    }
    let v = low as i32;
    if negative { v.wrapping_neg() } else { v }
}

/// The data fixers that touch options Ruthenium imports, for a file of data version
/// `version` (`DataFixers`, oldest first).
fn fix(values: &mut HashMap<String, String>, version: i32) {
    if version < 1936 {
        // `OptionsAddTextBackgroundFix`: the text's ground from the chat's opacity.
        if let Some(opacity) = values.get("chatOpacity") {
            let ground = java_double(opacity).map_or(0.5, |o| (0.9 * o + 0.1) / 2.0);
            values.insert("textBackgroundOpacity".into(), java_double_string(ground));
        }
    }
    if version < 2556 {
        // `OptionsFancyGraphicsToGraphicsModeFix`.
        if let Some(fancy) = values.remove("fancyGraphics") {
            let mode = if fancy == "true" { "1" } else { "0" };
            values.insert("graphicsMode".into(), mode.into());
        }
    }
    if version < 3214 {
        // `OptionsAmbientOcclusionFix`: Smooth Lighting's old levels.
        if let Some(ao) = values.get_mut("ao") {
            match ao.as_str() {
                "0" => *ao = "false".into(),
                "1" | "2" => *ao = "true".into(),
                _ => {}
            }
        }
    }
    if version < 4651 {
        // `OptionsGraphicsModeSplitFix`: fast, fancy or fabulous, fancy without a mode.
        let mode = values.get("graphicsMode").cloned();
        for (field, fast, fancy, fabulous) in [
            ("cutoutLeaves", "false", "true", "true"),
            ("weatherRadius", "5", "10", "10"),
            ("vignette", "false", "true", "true"),
            ("improvedTransparency", "false", "false", "true"),
        ] {
            let value = match mode.as_deref() {
                Some("2") => fabulous,
                Some("0") => fast,
                _ => fancy,
            };
            values.insert(field.into(), value.into());
        }
    }
}

/// `Double.parseDouble`: trimmed, an optional `d` or `f` at the end, `NaN` and `Infinity`
/// by those names only (hexadecimal forms are not read here).
fn java_double(s: &str) -> Option<f64> {
    let t = s.trim_matches(|c: char| c <= ' ');
    let body = t.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(t);
    let unsigned = body.strip_prefix(['-', '+']).unwrap_or(body);
    match unsigned {
        "NaN" | "Infinity" => t.parse::<f64>().ok().or(Some(if body.starts_with('-') {
            f64::NEG_INFINITY
        } else if unsigned == "NaN" {
            f64::NAN
        } else {
            f64::INFINITY
        })),
        u if u
            .chars()
            .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') =>
        {
            None
        }
        _ => body.parse().ok(),
    }
}

/// `String.valueOf(double)`, closely enough for a value read back as a number.
fn java_double_string(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        format!("{v:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("vanilla_options_golden.rs");
    include!("vanilla_options_auto_jump_golden.rs");

    /// The options Ruthenium imports, each as the golden prints it (`show`).
    fn shown(v: &VanillaOptions, name: &str) -> Option<String> {
        let double = |d: f64| format!("{d:?}");
        match name {
            "fov" => v.fov().map(|d| d.to_string()),
            "guiScale" => v.gui_scale().map(|d| d.to_string()),
            "maxFps" => v.max_fps().map(|d| d.to_string()),
            "renderDistance" => v.int_range(name, 2, 32, 12).map(|d| d.to_string()),
            "biomeBlendRadius" => v.int_range(name, 0, 7, 2).map(|d| d.to_string()),
            "cloudRange" => v.int_range(name, 2, 128, 128).map(|d| d.to_string()),
            "weatherRadius" => v.int_range(name, 3, 10, 10).map(|d| d.to_string()),
            "sprintWindow" => v.int_range(name, 0, 10, 7).map(|d| d.to_string()),
            "gamma"
            | "damageTiltStrength"
            | "glintSpeed"
            | "glintStrength"
            | "chatOpacity"
            | "textBackgroundOpacity"
            | "chatScale"
            | "chatLineSpacing"
            | "chatWidth"
            | "chatHeightFocused"
            | "chatHeightUnfocused"
            | "mouseSensitivity" => v.unit(name).map(double),
            "fovEffectScale" => v.fov_effects().map(double),
            "entityDistanceScaling" => v.entity_distance().map(double),
            "chunkSectionFadeInTime" => v.chunk_fade().map(double),
            "mouseWheelSensitivity" => v.wheel_sensitivity().map(double),
            "attackIndicator" => v
                .wrapped(name, 3)
                .map(|i| ["OFF", "CROSSHAIR", "HOTBAR"][i].into()),
            "particles" => v
                .wrapped(name, 3)
                .map(|i| ["ALL", "DECREASED", "MINIMAL"][i].into()),
            "chatVisibility" => v
                .wrapped(name, 3)
                .map(|i| ["FULL", "SYSTEM", "HIDDEN"][i].into()),
            "renderClouds" => v.clouds().map(|i| ["false", "fast", "true"][i].into()),
            "mainHand" => v
                .named(name, &["left", "right"])
                .map(|i| ["left", "right"][i].into()),
            "bobView"
            | "entityShadows"
            | "vignette"
            | "enableVsync"
            | "fullscreen"
            | "operatorItemsTab"
            | "highContrastBlockOutline"
            | "hideLightningFlashes"
            | "toggleAttack"
            | "toggleUse"
            | "autoJump"
            | "discrete_mouse_scroll"
            | "allowServerListing"
            | "backgroundForChatOnly"
            | "chatColors"
            | "ao" => v.boolean(name).map(|b| b.to_string()),
            "lastServer" => v.raw(name).map(str::to_owned),
            n if n == "advancedItemTooltips" || n.starts_with("modelPart_") => {
                v.plain_boolean(n).map(|b| b.to_string())
            }
            _ => None,
        }
    }

    const IMPORTED: &[&str] = &[
        "fov",
        "guiScale",
        "maxFps",
        "renderDistance",
        "biomeBlendRadius",
        "cloudRange",
        "weatherRadius",
        "sprintWindow",
        "gamma",
        "damageTiltStrength",
        "glintSpeed",
        "glintStrength",
        "chatOpacity",
        "textBackgroundOpacity",
        "chatScale",
        "chatLineSpacing",
        "chatWidth",
        "chatHeightFocused",
        "chatHeightUnfocused",
        "fovEffectScale",
        "entityDistanceScaling",
        "chunkSectionFadeInTime",
        "mouseWheelSensitivity",
        "attackIndicator",
        "particles",
        "chatVisibility",
        "renderClouds",
        "mainHand",
        "bobView",
        "entityShadows",
        "vignette",
        "enableVsync",
        "fullscreen",
        "operatorItemsTab",
        "highContrastBlockOutline",
        "hideLightningFlashes",
        "toggleAttack",
        "toggleUse",
        "autoJump",
        "discrete_mouse_scroll",
        "allowServerListing",
        "backgroundForChatOnly",
        "chatColors",
        "lastServer",
        "advancedItemTooltips",
        "modelPart_cape",
        "modelPart_jacket",
        "modelPart_left_sleeve",
        "modelPart_right_sleeve",
        "modelPart_left_pants_leg",
        "modelPart_right_pants_leg",
        "modelPart_hat",
        "mouseSensitivity",
        "ao",
    ];

    #[test]
    fn the_wheel_sliders_steps_are_vanillas() {
        for (i, (bits, _)) in (-200..=100).zip(LOG_MOUSE) {
            assert_eq!(log_mouse(i).to_bits(), bits, "{i}");
        }
        for (i, (_, unlogged)) in (-200..=100).zip(LOG_MOUSE) {
            assert_eq!(unlog_mouse(log_mouse(i)), unlogged, "{i}");
        }
    }

    #[test]
    fn options_read_as_vanilla_reads_them() {
        let mut wrong = Vec::new();
        for (text, want) in OPTIONS_GOLDEN.iter().chain(AUTO_JUMP_OPTIONS_GOLDEN) {
            let v = VanillaOptions::read(text);
            let stop = want
                .iter()
                .find(|w| w.0 == "!abort")
                .map(|w| w.1.to_owned());
            if v.stopped_at != stop {
                wrong.push(format!(
                    "{text:?}: stopped at {:?}, vanilla at {stop:?}",
                    v.stopped_at
                ));
            }
            for name in IMPORTED {
                let vanilla = want.iter().find(|w| w.0 == *name).map(|w| w.1);
                let ours = shown(&v, name);
                let same = match (vanilla, &ours) {
                    (Some(a), Some(b)) => {
                        a == b
                            || a.parse::<f64>()
                                .ok()
                                .zip(b.parse::<f64>().ok())
                                .is_some_and(|(x, y)| x.to_bits() == y.to_bits())
                    }
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    wrong.push(format!(
                        "{text:?}: {name} is {ours:?}, vanilla's {vanilla:?}"
                    ));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
