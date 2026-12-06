//! What a text component's characters do when they are clicked or pointed at: a style's
//! click event, hover event and insertion (`Style.clickEvent`, `hoverEvent`, `insertion`,
//! read by `Style.Serializer.MAP_CODEC`), merged down the component tree as
//! `Style.applyTo` merges them. [`StyledText::from_nbt_active`] keeps them, a table of
//! them beside its spans; a span's [`Style::active`] is its row.
//!
//! Vanilla refuses a whole component when one of these fields cannot be read; here such a
//! field is left out, the rest of the component kept.

use std::sync::Arc;

use super::{Style, StyledText};
use crate::dialog::{self, ClickEvent, ItemTemplate};
use crate::nbt::{Compound, Tag};
use crate::wire;

/// The most rows a text's table keeps: deeper styles take their parent's.
const MAX_ACTIVES: usize = 4096;

/// What a run of text does (`Style`'s click event, hover event and insertion).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Active {
    pub click: Option<ClickEvent>,
    pub hover: Option<HoverEvent>,
    /// Shift+click puts it in the chat's edit box.
    pub insertion: Option<String>,
}

// (Tags compare as their values do; a NaN in one is not a key anything is looked up by.)
impl Eq for Active {}

/// `HoverEvent`: what shows over the text while the pointer is on it.
#[derive(Debug, Clone, PartialEq)]
pub enum HoverEvent {
    /// `show_text`: a component.
    ShowText(Arc<Tag>),
    /// `show_item`: an item's tooltip (`ItemStackTemplate.MAP_CODEC`).
    ShowItem(ItemTemplate),
    /// `show_entity`: an entity's type, UUID and name (`EntityTooltipInfo`).
    ShowEntity {
        id: String,
        uuid: u128,
        name: Option<Arc<Tag>>,
    },
}

/// `ClickEvent.CODEC`: the action by its own name (`open_url`, not namespaced) and its
/// fields; `open_file` is not taken from a server (`filterForSerialization`).
pub fn read_click(c: &Compound) -> Option<ClickEvent> {
    let Some(Tag::String(action)) = c.get("action") else {
        return None;
    };
    let known = [
        "open_url",
        "run_command",
        "suggest_command",
        "change_page",
        "copy_to_clipboard",
        "show_dialog",
        "custom",
    ];
    if !known.contains(&action.as_str()) {
        return None;
    }
    dialog::read_click_event(&format!("minecraft:{action}"), c, 0).ok()
}

/// `HoverEvent.CODEC`: `show_text`, `show_item` or `show_entity` with its fields.
pub fn read_hover(c: &Compound) -> Option<HoverEvent> {
    let Some(Tag::String(action)) = c.get("action") else {
        return None;
    };
    match action.as_str() {
        "show_text" => Some(HoverEvent::ShowText(Arc::new(c.get("value")?.clone()))),
        "show_item" => dialog::read_item_fields(c).ok().map(HoverEvent::ShowItem),
        "show_entity" => {
            let Some(Tag::String(id)) = c.get("id") else {
                return None;
            };
            if !wire::valid_identifier(id) {
                return None;
            }
            let name = c.get("name").map(|t| Arc::new(t.clone()));
            Some(HoverEvent::ShowEntity {
                id: wire::full_identifier(id),
                uuid: read_uuid(c.get("uuid")?)?,
                name,
            })
        }
        _ => None,
    }
}

/// `UUIDUtil.LENIENT_CODEC`: four ints (an int array, or a list of them), or the text
/// form (`UUID.fromString`).
pub fn read_uuid(t: &Tag) -> Option<u128> {
    let ints: Vec<i32> = match t {
        Tag::IntArray(a) => a.clone(),
        Tag::List(l) => l
            .iter()
            .map(|t| match t {
                Tag::Int(n) => Some(*n),
                _ => None,
            })
            .collect::<Option<_>>()?,
        Tag::String(s) => return uuid_from_string(s),
        _ => return None,
    };
    if ints.len() != 4 {
        return None;
    }
    Some(
        ints.iter()
            .fold(0u128, |v, &i| v << 32 | u128::from(i as u32)),
    )
}

fn compound(t: Option<&Tag>) -> Option<&Compound> {
    match t {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    }
}

/// `UUID.fromString`: five groups of hex digits between dashes, at most 8, 4, 4, 4 and
/// 12 of them.
fn uuid_from_string(s: &str) -> Option<u128> {
    if s.len() > 36 {
        return None;
    }
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    let mut v = 0u128;
    for (part, (max, bits)) in parts
        .iter()
        .zip([(8, 32), (4, 16), (4, 16), (4, 16), (12, 48)])
    {
        if part.is_empty() || part.len() > max || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        v = v << bits | u128::from_str_radix(part, 16).ok()?;
    }
    Some(v)
}

/// `UUID.toString`: `8-4-4-4-12` lower-case hex digits.
pub fn uuid_string(uuid: u128) -> String {
    let h = format!("{uuid:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

impl StyledText {
    /// A component in its NBT form, translated with `lang`, with what its characters do:
    /// the spans' [`Style::active`] are rows of [`Self::actives`].
    pub fn from_nbt_active(tag: &Tag, lang: &dyn super::Lang) -> StyledText {
        let mut t = StyledText {
            actives: Some(Vec::new()),
            ..StyledText::default()
        };
        t.component_nbt(tag, Style::default(), 0, lang, &mut super::Budget::new());
        t
    }

    /// What the spans do, by their [`Style::active`] (empty unless read with
    /// [`Self::from_nbt_active`]).
    pub fn actives(&self) -> &[Active] {
        self.actives.as_deref().unwrap_or(&[])
    }

    /// Takes the table of what the spans do.
    pub fn take_actives(&mut self) -> Vec<Active> {
        self.actives.take().unwrap_or_default()
    }

    /// `Style.applyTo` for the three fields: `style` (a component's own, already over its
    /// parent's) with the click event, hover event and insertion `c` states over those of
    /// `parent`, as a new row when it states any.
    pub(super) fn active_over(
        &mut self,
        c: &Compound,
        mut style: Style,
        parent: Option<u32>,
    ) -> Style {
        let Some(table) = self.actives.as_mut() else {
            return style;
        };
        let (click, hover, insertion) = (
            c.get("click_event"),
            c.get("hover_event"),
            c.get("insertion"),
        );
        if click.is_none() && hover.is_none() && insertion.is_none() {
            return style;
        }
        if table.len() >= MAX_ACTIVES {
            return style;
        }
        let base = parent
            .and_then(|i| table.get(i as usize))
            .cloned()
            .unwrap_or_default();
        let active = Active {
            click: compound(click).and_then(read_click).or(base.click),
            hover: compound(hover).and_then(read_hover).or(base.hover),
            insertion: match insertion {
                Some(Tag::String(s)) => Some(s.clone()),
                _ => base.insertion,
            },
        };
        style.active = Some(table.len() as u32);
        table.push(active);
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::Compound;

    /// The shared generator (`TextActiveGolden.java`): a 64-bit LCG.
    struct Gen(u64);

    impl Gen {
        fn next(&mut self, n: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % u64::from(n)) as u32
        }

        fn text(&mut self, codes: bool) -> String {
            let mut s = String::new();
            for _ in 0..self.next(6) {
                match self.next(if codes { 8 } else { 5 }) {
                    0 | 1 => s.push('a'),
                    2 => s.push('b'),
                    3 => s.push(' '),
                    4 => s.push('c'),
                    5 => s.push_str("\u{a7}a"),
                    6 => s.push_str("\u{a7}l"),
                    _ => s.push_str("\u{a7}r"),
                }
            }
            s
        }

        fn click(&mut self) -> Compound {
            let mut c = Compound::new();
            let n = self.next(100);
            let s = |v: String| Tag::String(v);
            match self.next(6) {
                0 => {
                    c.put("action", s("open_url".into()));
                    c.put("url", s(format!("https://e.x/{n}")));
                }
                1 => {
                    c.put("action", s("run_command".into()));
                    let slash = if self.next(2) == 0 { "/" } else { "" };
                    c.put("command", s(format!("{slash}say {n}")));
                }
                2 => {
                    c.put("action", s("suggest_command".into()));
                    c.put("command", s(format!("/t {n}")));
                }
                3 => {
                    c.put("action", s("copy_to_clipboard".into()));
                    c.put("value", s(format!("v{n}")));
                }
                4 => {
                    c.put("action", s("change_page".into()));
                    c.put("page", Tag::Int(1 + n as i32));
                }
                _ => {
                    c.put("action", s("custom".into()));
                    c.put("id", s(format!("x:c{n}")));
                    if self.next(2) == 0 {
                        c.put("payload", Tag::Int(n as i32));
                    }
                }
            }
            c
        }

        fn hover(&mut self) -> Compound {
            let mut c = Compound::new();
            let s = |v: &str| Tag::String(v.into());
            match self.next(3) {
                0 => {
                    c.put("action", s("show_text"));
                    if self.next(2) == 0 {
                        let t = self.text(false);
                        c.put("value", s(&t));
                    } else {
                        let mut v = Compound::new();
                        v.put("text", s(&format!("h{}", self.next(10))));
                        c.put("value", Tag::Compound(v));
                    }
                }
                1 => {
                    c.put("action", s("show_item"));
                    let id = if self.next(2) == 0 {
                        "minecraft:stone"
                    } else {
                        "stick"
                    };
                    c.put("id", s(id));
                    if self.next(2) == 0 {
                        c.put("count", Tag::Int(1 + self.next(5) as i32));
                    }
                }
                _ => {
                    c.put("action", s("show_entity"));
                    let id = if self.next(2) == 0 {
                        "minecraft:pig"
                    } else {
                        "cow"
                    };
                    c.put("id", s(id));
                    let a = self.next(1000) as i32;
                    let b = -(self.next(1000) as i32);
                    c.put("uuid", Tag::IntArray(vec![a, 7, b, 1]));
                    if self.next(2) == 0 {
                        c.put("name", s(&format!("n{}", self.next(10))));
                    }
                }
            }
            c
        }

        fn style(&mut self, c: &mut Compound) {
            if self.next(3) == 0 {
                c.put("color", Tag::String("red".into()));
            }
            if self.next(4) == 0 {
                c.put("bold", Tag::Byte(1));
            }
            if self.next(3) == 0 {
                c.put("click_event", Tag::Compound(self.click()));
            }
            if self.next(3) == 0 {
                c.put("hover_event", Tag::Compound(self.hover()));
            }
            if self.next(4) == 0 {
                c.put("insertion", Tag::String(format!("i{}", self.next(10))));
            }
        }

        fn compound(&mut self, depth: u32) -> Compound {
            let mut c = Compound::new();
            if self.next(3) == 0 {
                c.put("translate", Tag::String(format!("zz.k{}", self.next(3))));
                if self.next(2) == 0 {
                    let f = if self.next(2) == 0 { "%s-%s" } else { "f%1$s" };
                    c.put("fallback", Tag::String(f.into()));
                }
                let n = self.next(3);
                let with: Vec<Tag> = (0..n)
                    .map(|_| Tag::Compound(self.compound(depth + 1)))
                    .collect();
                if n > 0 {
                    c.put("with", Tag::List(with));
                }
            } else {
                let t = self.text(true);
                c.put("text", Tag::String(t));
            }
            self.style(&mut c);
            if depth < 3 && self.next(3) == 0 {
                let n = 1 + self.next(3);
                let extra: Vec<Tag> = (0..n).map(|_| self.component(depth + 1)).collect();
                c.put("extra", Tag::List(extra));
            }
            c
        }

        fn component(&mut self, depth: u32) -> Tag {
            match self.next(if depth >= 3 { 2 } else { 4 }) {
                0 => Tag::String(self.text(true)),
                3 => {
                    let n = 1 + self.next(3);
                    Tag::List(
                        (0..n)
                            .map(|_| Tag::Compound(self.compound(depth + 1)))
                            .collect(),
                    )
                }
                _ => Tag::Compound(self.compound(depth)),
            }
        }
    }

    /// What `TextActiveGolden.actions` prints of a character's style.
    fn actions(a: Option<&Active>) -> String {
        let Some(a) = a else { return String::new() };
        let mut b = String::new();
        if let Some(click) = &a.click {
            let (name, value) = match click {
                ClickEvent::OpenUrl(u) => ("open_url", u.clone()),
                ClickEvent::RunCommand(c) => ("run_command", c.clone()),
                ClickEvent::SuggestCommand(c) => ("suggest_command", c.clone()),
                ClickEvent::CopyToClipboard(v) => ("copy_to_clipboard", v.clone()),
                ClickEvent::ChangePage(p) => ("change_page", p.to_string()),
                ClickEvent::Custom { id, payload } => (
                    "custom",
                    match payload {
                        Some(Tag::Int(n)) => format!("{id} {n}"),
                        Some(t) => format!("{id} {t:?}"),
                        None => format!("{id} -"),
                    },
                ),
                ClickEvent::ShowDialog(_) => ("show_dialog", "?".into()),
            };
            b.push_str(&format!("C{name}:{value}"));
        }
        if let Some(hover) = &a.hover {
            b.push_str("|H");
            match hover {
                HoverEvent::ShowText(t) => {
                    b.push_str("show_text:");
                    b.push_str(&StyledText::from_nbt_in(t, &()).plain());
                }
                HoverEvent::ShowItem(i) => b.push_str(&format!("show_item:{} {}", i.id, i.count)),
                HoverEvent::ShowEntity { id, uuid, name } => {
                    let name = name
                        .as_ref()
                        .map_or("-".to_owned(), |n| StyledText::from_nbt_in(n, &()).plain());
                    b.push_str(&format!("show_entity:{id} {} {name}", uuid_string(*uuid)));
                }
            }
        }
        if let Some(i) = &a.insertion {
            b.push_str("|I");
            b.push_str(i);
        }
        b
    }

    fn fnv(hash: &mut u64, v: u32) {
        for i in 0..4 {
            *hash = (*hash ^ u64::from(v >> (8 * i) & 0xFF)).wrapping_mul(0x100000001B3);
        }
    }

    #[test]
    fn what_characters_do_is_read_and_merged_as_vanilla_does() {
        let mut wrong = Vec::new();
        for (case, want) in super::super::active_golden::TEXT_ACTIVE_GOLDEN
            .iter()
            .enumerate()
        {
            let mut g = Gen((case as u64).wrapping_mul(104729).wrapping_add(7));
            let tag = g.component(0);
            let text = StyledText::from_nbt_active(&tag, &());
            let mut hash = 0xCBF29CE484222325u64;
            for span in &text.spans {
                let a = actions(
                    span.style
                        .active
                        .and_then(|i| text.actives().get(i as usize)),
                );
                for c in span.text.chars() {
                    fnv(&mut hash, c as u32);
                    fnv(&mut hash, a.encode_utf16().count() as u32);
                    for u in a.encode_utf16() {
                        fnv(&mut hash, u32::from(u));
                    }
                }
            }
            if hash != *want {
                wrong.push(case);
            }
        }
        assert!(wrong.is_empty(), "{} cases differ: {wrong:?}", wrong.len());
    }

    #[test]
    fn uuids_read_as_ints_or_text_and_print_as_java_does() {
        let ints = Tag::IntArray(vec![1, 2, -3, 4]);
        let v = read_uuid(&ints).unwrap();
        assert_eq!(uuid_string(v), "00000001-0000-0002-ffff-fffd00000004");
        assert_eq!(read_uuid(&Tag::String(uuid_string(v))), Some(v));
        assert_eq!(
            read_uuid(&Tag::String("1-2-3-4-5".into())),
            Some(0x1_0002_0003_0004_0000_0000_0005)
        );
        assert_eq!(read_uuid(&Tag::String("1-2-3-4".into())), None);
        assert_eq!(read_uuid(&Tag::IntArray(vec![1, 2, 3])), None);
    }
}
