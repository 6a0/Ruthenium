//! The parse, the suggestions and the usage lines against 26.3's own dispatcher
//! (`SuggestGolden.java`, a research tool): vanilla's server commands, sent as the
//! commands packet and read back by the client's node builder, with a made-up
//! `ClientSuggestionProvider` (three players, two teams, three levels, the synced
//! registries of the built-in data, a few tags, the crosshair on a block or an
//! entity, selectors allowed or not). Every prefix of about 130 commands is a
//! case (with the caret at its end, and once inside the whole command); among them
//! SNBT values, text components, styles, NBT paths, items with components and item
//! predicates, half typed and malformed.

use ruthenium_protocol::commands::CommandTree;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::wire::Reader;

use super::dispatcher::Dispatcher;
use super::source::{Source, Target};
use super::suggest::{Asks, CommandSuggestions, Ctx, Input, UsageLine};

struct Case {
    selectors: bool,
    block: bool,
    /// Only where the parse stopped and the arguments are compared (for an argument
    /// read only in part; none is now).
    partial: bool,
    input: &'static str,
    cursor: usize,
    end: usize,
    errors: &'static [&'static str],
    arguments: &'static [(&'static str, usize, usize)],
    suggestions: (&'static str, &'static [(&'static str, &'static str)]),
    usage: &'static [&'static str],
}

/// A batch of cases: whether selectors are allowed, the crosshair is on a block and the
/// case is partial, the input and the caret.
type Batch = &'static [(bool, bool, bool, &'static str, usize)];

include!("suggest_golden.rs");

/// Vanilla's command tree, as the golden has it.
pub(super) fn tree() -> CommandTree {
    let bytes: Vec<u8> = (0..TREE.len() / 2)
        .map(|i| u8::from_str_radix(&TREE[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    let mut r = Reader::new(&bytes);
    let t = CommandTree::read(&mut r).unwrap();
    r.finish().unwrap();
    t
}

/// The registry ids of a static registry's elements.
fn id_of(registry: &str, name: &str) -> u32 {
    ruthenium_data::v26_3::registries::registry(registry)
        .and_then(|r| r.id_of(name))
        .unwrap_or_else(|| panic!("{registry} {name}"))
}

/// The golden's made-up client data.
pub(super) fn source(selectors: bool, block: bool) -> Source {
    let mut tags: Vec<(String, super::source::RegistryTags)> = Vec::new();
    for &(registry, tag, members) in TAGS {
        let ids = match registry {
            "minecraft:enchantment" | "minecraft:entity_type" => {
                (0..members.len() as u32).collect()
            }
            _ => members.iter().map(|m| id_of(registry, m)).collect(),
        };
        match tags.iter_mut().find(|(r, _)| r == registry) {
            Some((_, t)) => t.push((tag.to_owned(), ids)),
            None => tags.push((registry.to_owned(), vec![(tag.to_owned(), ids)])),
        }
    }
    Source {
        players: ["Developer", "Steve", "alex_01"].map(String::from).to_vec(),
        custom_completions: ["hello", "Hi_there"].map(String::from).to_vec(),
        teams: ["red", "Blue_Team"].map(String::from).to_vec(),
        levels: [
            "minecraft:overworld",
            "minecraft:the_nether",
            "minecraft:the_end",
        ]
        .map(String::from)
        .to_vec(),
        selectors,
        deny_restricted: false,
        registries: std::sync::Arc::new(
            SYNCED
                .iter()
                .map(|&(r, e)| (r.to_owned(), e.iter().map(|&s| s.to_owned()).collect()))
                .collect(),
        ),
        tags: std::sync::Arc::new(tags),
        sounds: std::sync::Arc::new(
            [
                "minecraft:entity.pig.ambient",
                "minecraft:block.stone.break",
                "mod:custom/sound",
            ]
            .map(String::from)
            .to_vec(),
        ),
        post_effects: ["minecraft:creeper", "minecraft:spider"]
            .map(String::from)
            .to_vec(),
        target: if block {
            Target::Block {
                pos: [10, 64, -5],
                location: [10.5, 64.125, -4.0],
            }
        } else {
            Target::Entity(0x0123abcd_0000_4000_8000_00000000beef)
        },
    }
}

/// `SuggestGolden.esc`.
fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                o.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => o.push(c),
        }
    }
    o
}

fn error_text(e: &super::error::CommandError) -> String {
    let mut s = e.key.to_owned();
    for a in &e.args {
        s.push('|');
        s.push_str(a);
    }
    s.push('@');
    s.push_str(&e.cursor.map_or(-1, |c| c as i64).to_string());
    s
}

fn tooltip_text(t: Option<&Tag>) -> String {
    match t {
        None => String::new(),
        Some(Tag::String(s)) => s.clone(),
        Some(Tag::Compound(c)) => match c.get("translate") {
            Some(Tag::String(k)) => format!("#{k}"),
            _ => format!("{c:?}"),
        },
        Some(other) => format!("{other:?}"),
    }
}

/// `SuggestGolden.fnv`.
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The edit box, for the usage lines.
pub(super) struct Field {
    pub value: String,
    pub cursor: usize,
    pub ghost: Option<String>,
}

impl Input for Field {
    fn value(&self) -> String {
        self.value.clone()
    }
    fn cursor(&self) -> usize {
        self.cursor
    }
    fn set_value(&mut self, value: &str) {
        self.value = value.to_owned();
        self.cursor = value.chars().count();
    }
    fn set_cursor(&mut self, at: usize) {
        self.cursor = at;
    }
    fn set_suggestion(&mut self, s: Option<String>) {
        self.ghost = s;
    }
}

/// A case's line as `SuggestGolden.emit` prints it.
fn line(
    tree: &CommandTree,
    sources: &[Source; 4],
    (selectors, block, partial): (bool, bool, bool),
    input: &str,
    cursor: usize,
) -> String {
    let src = &sources[usize::from(selectors) * 2 + usize::from(block)];
    let d = Dispatcher::new(tree, src);
    let parse = d.parse(input, usize::from(input.starts_with('/')));
    let errors: Vec<String> = parse
        .errors
        .iter()
        .map(|(_, e)| format!("\"{}\"", esc(&error_text(e))))
        .collect();
    let arguments: Vec<String> = parse
        .context
        .last_child()
        .arguments
        .iter()
        .map(|a| format!("(\"{}\", {}, {})", esc(&a.name), a.start, a.end))
        .collect();
    let completion = d.completion(&parse, cursor);
    let suggestions = if completion.asks() > 0 {
        format!("\"ASK:{}\", &[]", esc(&completion.asked))
    } else {
        let s = completion.merge(None).unwrap();
        let mut all = String::new();
        let mut first = Vec::new();
        for x in &s.list {
            let t = tooltip_text(x.tooltip.as_ref());
            all.push_str(&x.text);
            all.push('\u{1}');
            all.push_str(&t);
            all.push('\u{2}');
            if first.len() < 8 {
                first.push(format!("(\"{}\", \"{}\")", esc(&x.text), esc(&t)));
            }
        }
        format!(
            "\"{}..{} {} {:x}\", &[{}]",
            s.start,
            s.end,
            s.list.len(),
            fnv(&all),
            first.join(", ")
        )
    };
    let mut usage = Vec::new();
    if completion.asks() == 0 {
        let mut cs = CommandSuggestions::new();
        let mut field = Field {
            value: input.to_owned(),
            cursor,
            ghost: None,
        };
        let mut asks = Asks::default();
        let mut ctx = Ctx {
            tree,
            source: src,
            asks: &mut asks,
            auto: false,
        };
        cs.update(&mut field, &mut ctx);
        let (lines, at) = cs.usage();
        if let Some(at) = at {
            usage.push(format!("@{at}"));
        }
        for l in lines {
            usage.push(match l {
                UsageLine::Error { error, .. } => format!("E:{}", error_text(error)),
                UsageLine::Usage(u) => format!("U:{u}"),
                UsageLine::NotAllowed(key) => format!("N:{key}"),
            });
        }
    }
    let usage: Vec<String> = usage.iter().map(|u| format!("\"{}\"", esc(u))).collect();
    let (errors, suggestions, usage) = if partial {
        (Vec::new(), "\"-\", &[]".to_owned(), Vec::new())
    } else {
        (errors, suggestions, usage)
    };
    format!(
        "Case {{ selectors: {selectors}, block: {block}, partial: {partial}, input: \"{}\", cursor: {cursor}, end: {}, errors: &[{}], arguments: &[{}], suggestions: ({suggestions}), usage: &[{}] }},",
        esc(input),
        parse.cursor,
        errors.join(", "),
        arguments.join(", "),
        usage.join(", ")
    )
}

/// The golden's own line for a case.
fn expected(c: &Case) -> String {
    let errors: Vec<String> = c.errors.iter().map(|e| format!("\"{}\"", esc(e))).collect();
    let arguments: Vec<String> = c
        .arguments
        .iter()
        .map(|(n, s, e)| format!("(\"{}\", {s}, {e})", esc(n)))
        .collect();
    let first: Vec<String> = c
        .suggestions
        .1
        .iter()
        .map(|(t, tip)| format!("(\"{}\", \"{}\")", esc(t), esc(tip)))
        .collect();
    let usage: Vec<String> = c.usage.iter().map(|u| format!("\"{}\"", esc(u))).collect();
    format!(
        "Case {{ selectors: {}, block: {}, partial: {}, input: \"{}\", cursor: {}, end: {}, errors: &[{}], arguments: &[{}], suggestions: (\"{}\", &[{}]), usage: &[{}] }},",
        c.selectors,
        c.block,
        c.partial,
        esc(c.input),
        c.cursor,
        c.end,
        errors.join(", "),
        arguments.join(", "),
        esc(c.suggestions.0),
        first.join(", "),
        usage.join(", ")
    )
}

#[test]
fn parses_suggestions_and_usage_are_vanillas() {
    let tree = tree();
    let sources = [
        source(false, false),
        source(false, true),
        source(true, false),
        source(true, true),
    ];
    let mut wrong = Vec::new();
    for c in CASES {
        let ours = line(
            &tree,
            &sources,
            (c.selectors, c.block, c.partial),
            c.input,
            c.cursor,
        );
        let theirs = expected(c);
        if ours != theirs {
            wrong.push(format!("ours:   {ours}\nvanilla:{theirs}"));
        }
    }
    if let Ok(path) = std::env::var("SUGGEST_DUMP") {
        let mut all = String::new();
        for c in CASES {
            all.push_str(&line(
                &tree,
                &sources,
                (c.selectors, c.block, c.partial),
                c.input,
                c.cursor,
            ));
            all.push('\n');
        }
        for &(cases, _) in BATCHES {
            for &(selectors, block, partial, input, cursor) in cases {
                all.push_str(&line(
                    &tree,
                    &sources,
                    (selectors, block, partial),
                    input,
                    cursor,
                ));
                all.push('\n');
            }
        }
        std::fs::write(path, all).unwrap();
    }
    let mut batches = Vec::new();
    for (i, &(cases, hash)) in BATCHES.iter().enumerate() {
        let mut all = String::new();
        for &(selectors, block, partial, input, cursor) in cases {
            all.push_str(&line(
                &tree,
                &sources,
                (selectors, block, partial),
                input,
                cursor,
            ));
            all.push('\n');
        }
        if fnv(&all) != hash {
            batches.push(format!("batch {i} ({:?} ..)", cases[0].3));
        }
    }
    assert!(
        wrong.is_empty() && batches.is_empty(),
        "{} of {} cases differ, and batches {:?}:\n{}",
        wrong.len(),
        CASES.len(),
        batches,
        wrong
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
