use std::cell::RefCell;
use std::collections::HashMap;

use ruthenium_assets::font::Glyph;
use ruthenium_assets::meta::GuiScaling;
use ruthenium_protocol::commands::{CommandNode, CommandTree, NodeKind};
use ruthenium_sim::command::source::Source;
use ruthenium_sim::command::suggest::Asks;

use super::*;
use crate::draw::SpriteInfo;

/// A font six wide throughout, sprites by their place in a list, and a server's
/// commands: `say` and `time set day`, and ten more.
struct Bench {
    font: Font,
    sprites: HudSprites,
    names: Vec<String>,
    lang: HashMap<String, String>,
    tree: CommandTree,
    source: Source,
    asks: Asks,
    layers: DialogLayers,
}

const SIZE: [i32; 2] = [640, 360];

impl Bench {
    fn new() -> Bench {
        let names = RefCell::new(Vec::new());
        let sprites = HudSprites::with(99, |id| {
            let mut list = names.borrow_mut();
            let at = list.len() as f32;
            list.push(id.path().to_owned());
            SpriteInfo {
                uv: [at, 0.0, at + 1.0, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        });
        let node = |text: &str, children: Vec<usize>| CommandNode {
            kind: NodeKind::Literal(text.into()),
            executable: children.is_empty(),
            restricted: false,
            children,
            redirect: None,
        };
        let mut nodes = vec![
            CommandNode {
                kind: NodeKind::Root,
                ..node("", (1..13).filter(|n| *n != 3).chain([13]).collect())
            },
            node("say", vec![]),
            node("time", vec![3]),
            node("set", vec![14]),
        ];
        nodes.extend((0..10).map(|n| node(&format!("x{n}"), vec![])));
        nodes.push(node("day", vec![]));
        Bench {
            font: Font::of_glyphs((' '..='~').map(|c| {
                let advance = 6.0;
                (
                    c,
                    Glyph {
                        advance,
                        ..Glyph::MISSING
                    },
                )
            })),
            sprites,
            names: names.into_inner(),
            lang: [
                ("advMode.setCommand", "Set Console Command for Block"),
                ("advMode.command", "Console Command"),
                ("advMode.previousOutput", "Previous Output"),
                ("gui.done", "Done"),
                ("gui.cancel", "Cancel"),
                ("commands.time.set", "Set the time to %s"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
            tree: CommandTree { nodes, root: 0 },
            source: Source::default(),
            asks: Asks::default(),
            layers: DialogLayers::default(),
        }
    }

    /// A frame of `s` with these events.
    fn frame(&mut self, s: &mut CommandScreen, events: Vec<UiEvent>) -> Vec<CommandOutcome> {
        s.layout(SIZE);
        let mut ctx = Ctx {
            tree: &self.tree,
            source: &self.source,
            asks: &mut self.asks,
            auto: true,
        };
        s.suggest_frame(&mut ctx);
        let mut out = Vec::new();
        for e in events {
            out.extend(s.event(e, &self.font, Some(&mut ctx)));
        }
        let cx = CommandDrawContext {
            sprites: &self.sprites,
            font: &self.font,
            lang: &self.lang,
            nick: None,
        };
        s.draw(&mut self.layers, &cx);
        out
    }

    /// The texts drawn, where, and their colours.
    fn texts(&self) -> Vec<(String, i32, i32, u32)> {
        (self.layers.layers().iter())
            .flat_map(|l| l.layout.texts[..l.layout.texts_used].iter())
            .map(|t| {
                let s = match &t.line {
                    Some(l) => l.chars.iter().map(|(c, _)| *c).collect(),
                    None => t.text.clone(),
                };
                (s, t.x as i32, t.y as i32, t.color)
            })
            .collect()
    }

    fn at(&self, text: &str) -> Option<(i32, i32, u32)> {
        let texts = self.texts();
        let t = texts.iter().find(|t| t.0 == text)?;
        Some((t.1, t.2, t.3))
    }

    /// Where the sprite was drawn: x, y, width, height.
    fn sprites(&self, name: &str) -> Vec<[f32; 4]> {
        (self.layers.layers()[0].layout.under.quads().iter())
            .filter(|q| q.texture == 99 && self.names[q.uv[0] as usize] == name)
            .map(|q| {
                let [x0, y0, x1, y1] = q.rect;
                [x0, y0, x1 - x0, y1 - y0]
            })
            .collect()
    }
}

fn key(scancode: u32) -> UiEvent {
    UiEvent::Key(UiKey {
        scancode,
        shift: false,
        ctrl: false,
        clipboard: None,
    })
}

fn click(x: i32, y: i32) -> Vec<UiEvent> {
    let (x, y) = (f64::from(x), f64::from(y));
    vec![
        UiEvent::Press {
            x,
            y,
            button: 1,
            shift: false,
        },
        UiEvent::Release { x, y, button: 1 },
    ]
}

fn typed(text: &str) -> Vec<UiEvent> {
    text.chars().map(UiEvent::Char).collect()
}

fn said(text: &str) -> Option<Arc<Tag>> {
    Some(literal(text))
}

fn done(command: &str, track_output: bool) -> CommandOutcome {
    CommandOutcome::Done {
        command: command.into(),
        track_output,
    }
}

/// `AbstractCommandBlockEditScreen.init` and `extractRenderState`, on a screen 640 by 360.
#[test]
fn the_screen_is_laid_out_as_the_games() {
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "say", said("[12:00] hi"), true);
    b.frame(&mut s, vec![key(scancode::ESCAPE)]);
    let grey = 0xFFA0_A0A0;
    let title = "Set Console Command for Block";
    let x = 320 - title.len() as i32 * 6 / 2;
    assert_eq!(b.at(title), Some((x, 20, WHITE)));
    assert_eq!(b.at("Console Command"), Some((171, 40, grey)));
    assert_eq!(b.at("Previous Output"), Some((171, 140, grey)));
    assert_eq!(b.at("say").map(|t| (t.0, t.1)), Some((174, 56)));
    assert_eq!(b.at("[12:00] hi"), Some((174, 156, 0xFF70_7070)));
    assert_eq!(b.at("O").map(|t| t.1), Some(156));
    assert_eq!(
        b.sprites("widget/text_field_highlighted"),
        [[170.0, 50.0, 300.0, 20.0]]
    );
    assert_eq!(
        b.sprites("widget/text_field"),
        [[170.0, 150.0, 276.0, 20.0]]
    );
    assert_eq!(
        b.sprites("widget/button"),
        [
            [450.0, 150.0, 20.0, 20.0],
            [166.0, 222.0, 150.0, 20.0],
            [324.0, 222.0, 150.0, 20.0]
        ]
    );
    // Without an output there is neither its label nor its box; its button stays.
    let mut s = CommandScreen::new(5, "say", None, true);
    b.frame(&mut s, vec![]);
    assert_eq!(b.at("Previous Output"), None);
    assert_eq!(b.sprites("widget/text_field"), [[0.0; 4]; 0]);
    assert_eq!(b.sprites("widget/button").len(), 3);
}

/// The suggestions show as it opens, under the box from where they go in it, over the
/// rest; Tab puts one in and Enter is Done.
#[test]
fn suggestions_open_under_the_command() {
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "time s", None, true);
    b.frame(&mut s, vec![]);
    // (A box with a border: from its own left, not its text's.)
    let x = 170 + 5 * 6 + 1;
    assert_eq!(b.at("set"), Some((x, 73, 0xFFFF_FF00)));
    assert_eq!(b.at("et").map(|t| t.1), Some(56));
    assert_eq!(b.layers.layers().len(), 2);
    assert_eq!(
        s.list_rect,
        Some(ListRect {
            x: 200,
            y: 71,
            width: 19,
            height: 12
        })
    );
    assert!(b.frame(&mut s, vec![key(scancode::TAB)]).is_empty());
    assert_eq!(s.command(), "time set");
    let mut events = typed(" ");
    events.push(key(scancode::TAB));
    events.push(key(scancode::RETURN));
    assert_eq!(b.frame(&mut s, events), [done("time set day", true)]);
    // Seven lines at most; a click takes one.
    let mut s = CommandScreen::new(5, "", None, true);
    b.frame(&mut s, vec![]);
    assert_eq!(s.list_rect.unwrap().height, 7 * 12);
    let first = b.texts().into_iter().filter(|t| t.2 >= 73 && t.2 < 155);
    let lines: Vec<String> = first.map(|t| t.0).collect();
    assert_eq!(lines.len(), 7);
    assert!(b.frame(&mut s, click(172, 73 + 12)).is_empty());
    assert_eq!(s.command(), lines[1]);
}

/// Escape hides the suggestions first, then closes; Cancel closes, Done sends.
#[test]
fn it_closes_without_a_word_or_with_the_command() {
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "sa", None, true);
    b.frame(&mut s, vec![]);
    assert!(b.frame(&mut s, vec![key(scancode::ESCAPE)]).is_empty());
    let out = b.frame(&mut s, vec![key(scancode::ESCAPE)]);
    assert_eq!(out, [CommandOutcome::Close]);
    let out = b.frame(&mut s, click(330, 230));
    assert_eq!(out, [CommandOutcome::Click, CommandOutcome::Close]);
    let out = b.frame(&mut s, click(170, 230));
    assert_eq!(out, [CommandOutcome::Click, done("sa", true)]);
}

/// The last output is hidden behind a dash while it isn't kept, and asked for as it is
/// again; translated texts read in the player's language.
#[test]
fn its_button_keeps_the_last_output_or_not() {
    let mut c = ruthenium_protocol::nbt::Compound::new();
    c.put("translate", Tag::String("commands.time.set".into()));
    c.put("with", Tag::List(vec![Tag::String("1000".into())]));
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "say", Some(Arc::new(Tag::Compound(c))), true);
    b.frame(&mut s, vec![]);
    assert!(b.at("Set the time to 1000").is_some());
    let out = b.frame(&mut s, click(455, 155));
    assert_eq!(out, [CommandOutcome::Click, CommandOutcome::Track(false)]);
    assert!(b.at("-").is_some() && b.at("X").is_some());
    assert!(b.at("Previous Output").is_some());
    // The wheel over it turns it too, without a click.
    let wheel = UiEvent::Scroll {
        x: 455.0,
        y: 155.0,
        amount: 1.0,
    };
    let out = b.frame(&mut s, vec![wheel]);
    assert_eq!(out, [CommandOutcome::Track(true)]);
    s.set_output(said("later"));
    b.frame(&mut s, vec![]);
    assert!(b.at("later").is_some() && b.at("O").is_some());
}

/// Tab goes round the widgets, the arrows to the next one that way; only the command
/// takes typing.
#[test]
fn the_keyboard_reaches_everything() {
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "say", said("hi"), true);
    // (The list is up for the command it opened with.)
    b.frame(&mut s, vec![key(scancode::ESCAPE)]);
    let mut seen = Vec::new();
    for _ in 0..5 {
        seen.push(s.focus);
        b.frame(&mut s, vec![key(scancode::TAB)]);
    }
    assert_eq!(seen, Part::ALL);
    assert_eq!(s.focus, Part::Command);
    b.frame(&mut s, vec![key(scancode::DOWN)]);
    assert!(s.focus == Part::Previous && !s.wants_text_input());
    b.frame(&mut s, typed("x"));
    b.frame(&mut s, vec![key(scancode::BACKSPACE)]);
    assert_eq!(
        (s.command().as_str(), s.previous.edit.value()),
        ("say", "hi".into())
    );
    b.frame(&mut s, vec![key(scancode::DOWN), key(scancode::RIGHT)]);
    assert_eq!(s.focus, Part::Cancel);
    let out = b.frame(&mut s, vec![key(scancode::SPACE)]);
    assert_eq!(out, [CommandOutcome::Click, CommandOutcome::Close]);
}

/// The mouse moves the caret, a second click takes the word, and what is taken copies.
#[test]
fn the_mouse_edits_the_command() {
    let mut b = Bench::new();
    let mut s = CommandScreen::new(5, "say big words", None, true);
    b.frame(&mut s, vec![key(scancode::ESCAPE)]);
    // Before the 'i' of "big": its text starts at 174.
    b.frame(&mut s, click(174 + 5 * 6, 60));
    assert_eq!(s.command.edit.cursor(), (5, 5));
    b.frame(&mut s, click(174 + 5 * 6, 60));
    assert_eq!(s.command.edit.highlighted(), "big ");
    let copy = UiEvent::Key(UiKey {
        scancode: scancode::C,
        shift: false,
        ctrl: true,
        clipboard: None,
    });
    let out = b.frame(&mut s, vec![copy]);
    assert_eq!(out, [CommandOutcome::Copy("big ".into())]);
    // A drag from there.
    let [press, _] = click(174, 60).try_into().unwrap();
    s.last_click = None;
    b.frame(&mut s, vec![press, UiEvent::Moved { x: 192.0, y: 60.0 }]);
    assert_eq!(s.command.edit.highlighted(), "say");
}

/// A long command shows its end, and a resized screen keeps what was typed.
#[test]
fn a_long_command_scrolls() {
    let mut b = Bench::new();
    let long = format!("say {}end", "x".repeat(200));
    let mut s = CommandScreen::new(5, &long, None, true);
    b.frame(&mut s, vec![]);
    let (text, x, ..) = b.texts().into_iter().find(|t| t.2 == 56).unwrap();
    assert!(text.ends_with("end") && x == 174, "{text} at {x}");
    assert!(text.len() as i32 * 6 <= 292, "{text}");
    b.frame(&mut s, typed("!"));
    s.layout([400, 300]);
    assert_eq!(s.command(), format!("{long}!"));
}
