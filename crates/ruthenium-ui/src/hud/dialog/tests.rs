use std::sync::Arc;
use std::time::{Duration, Instant};

use ruthenium_assets::Font;
use ruthenium_assets::font::Glyph;
use ruthenium_protocol::dialog::{AfterAction, ClickEvent, Dialog, Value};
use ruthenium_protocol::nbt::{Compound, Tag};

use super::layout::java_round;
use super::multiline::{Key, MultiField};
use super::*;
use crate::draw::SpriteInfo;
use crate::hud::HudSprites;

/// Every character six wide, a space four.
fn font() -> Font {
    let glyph = |advance| Glyph {
        advance,
        ..Glyph::MISSING
    };
    Font::of_glyphs((' '..='~').map(|c| (c, glyph(if c == ' ' { 4.0 } else { 6.0 }))))
}

fn lang() -> std::collections::HashMap<String, String> {
    [
        ("options.generic_value", "%s: %s"),
        ("gui.ok", "Ok"),
        ("gui.back", "Back"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

fn tag(v: &serde_json::Value) -> Tag {
    use serde_json::Value as J;
    match v {
        J::Bool(b) => Tag::Byte(i8::from(*b)),
        J::Number(n) => match n.as_i64() {
            Some(i) => Tag::Int(i as i32),
            None => Tag::Float(n.as_f64().unwrap() as f32),
        },
        J::String(s) => Tag::String(s.clone()),
        J::Array(a) => Tag::List(a.iter().map(tag).collect()),
        J::Object(o) => {
            let mut c = Compound::new();
            for (k, v) in o {
                c.put(k, tag(v));
            }
            Tag::Compound(c)
        }
        J::Null => Tag::String(String::new()),
    }
}

fn dialog(v: serde_json::Value) -> Arc<Dialog> {
    Arc::new(Dialog::from_tag(&tag(&v)).unwrap())
}

fn screen(d: Arc<Dialog>) -> DialogScreen {
    let mut s = DialogScreen::new(ScreenKind::Dialog {
        dialog: d,
        list: Vec::new(),
        items: Vec::new(),
    });
    s.layout([400, 300], &font(), &lang());
    s
}

fn key(code: u32) -> UiEvent {
    UiEvent::Key(UiKey {
        scancode: code,
        shift: false,
        ctrl: false,
        clipboard: None,
    })
}

fn tab(s: &mut DialogScreen, n: usize) {
    for _ in 0..n {
        s.event(key(scancode::TAB), &font());
    }
}

/// A form of every input, with a custom action of their values and a template.
fn form() -> Arc<Dialog> {
    dialog(serde_json::json!({
        "type": "multi_action", "title": "Form",
        "inputs": [
            {"type": "text", "key": "name", "label": "Name", "initial": "Al"},
            {"type": "boolean", "key": "ok", "label": "OK", "initial": true, "on_true": "yes"},
            {"type": "single_option", "key": "pick", "label": "Pick", "options": ["a", {"id": "b", "initial": true}, "c"]},
            {"type": "number_range", "key": "n", "label": "N", "start": 0, "end": 10, "step": 1, "initial": 3}
        ],
        "actions": [
            {"label": "Send", "action": {"type": "dynamic/custom", "id": "t:send"}},
            {"label": "Say", "action": {"type": "dynamic/run_command", "template": "say $(name) $(ok) $(pick) $(n)"}}
        ],
        "exit_action": {"label": "Back", "action": {"type": "custom", "id": "t:back"}}
    }))
}

fn list_of(d: &Arc<Dialog>) -> Vec<ruthenium_protocol::dialog::Button> {
    match &d.kind {
        ruthenium_protocol::dialog::Kind::MultiAction { actions, .. } => actions.clone(),
        _ => Vec::new(),
    }
}

fn form_screen() -> DialogScreen {
    let d = form();
    let mut s = DialogScreen::new(ScreenKind::Dialog {
        list: list_of(&d),
        dialog: d,
        items: Vec::new(),
    });
    s.layout([400, 300], &font(), &lang());
    s
}

fn rect(s: &DialogScreen, part: &str) -> [i32; 4] {
    s.debug_rects()
        .into_iter()
        .find(|(p, _)| p == part)
        .unwrap_or_else(|| panic!("no {part}"))
        .1
}

#[test]
fn a_notice_is_laid_out_as_its_screen_lays_it_out() {
    let s = screen(dialog(serde_json::json!({
        "type": "notice", "title": "Hello",
        "body": {"type": "plain_message", "contents": "one two", "width": 100},
    })));
    // The header: the title (5 x 6 wide) and the warning button, ten apart, in the
    // middle of the 33 units at the top.
    let (header_w, x0) = (30 + 10 + 20, (400 - 60) / 2);
    assert_eq!(rect(&s, "Title"), [x0, 7 + java_round(5.5), 30, 9]);
    assert_eq!(rect(&s, "Warning"), [x0 + 40, 7, 20, 20]);
    assert_eq!(header_w, 60);
    // The message: as wide as it says, a line high and four units around; 30 under
    // the header, in the middle of the scroll container, which keeps ten on each side.
    assert_eq!(rect(&s, "Message(0)"), [150, 63, 100, 17]);
    // The footer's button (OK, 150): its frame's middle, 33 high at the bottom.
    assert_eq!(rect(&s, "Footer(0)"), [125, 300 - 33 + 7, 150, 20]);
}

#[test]
fn inputs_start_at_their_initial_values() {
    let s = form_screen();
    assert_eq!(
        s.values(),
        [
            ("name".to_owned(), Value::Text("Al".into())),
            (
                "ok".to_owned(),
                Value::Boolean {
                    on: true,
                    text: "yes".into()
                }
            ),
            ("pick".to_owned(), Value::Plain("b".into())),
            (
                "n".to_owned(),
                Value::Number {
                    value: 3.0,
                    text: "3".into()
                }
            ),
        ]
    );
}

#[test]
fn tab_goes_round_the_warning_button_first_then_the_body_and_the_footer() {
    let mut s = form_screen();
    let mut order = Vec::new();
    for _ in 0..9 {
        tab(&mut s, 1);
        order.push(s.debug_focus());
    }
    assert_eq!(
        order,
        [
            "Warning",
            "Input(0)",
            "Input(1)",
            "Input(2)",
            "Input(3)",
            "List(0)",
            "List(1)",
            "Footer(0)",
            "Warning"
        ]
    );
    // Shift+Tab goes back.
    s.event(
        UiEvent::Key(UiKey {
            scancode: scancode::TAB,
            shift: true,
            ctrl: false,
            clipboard: None,
        }),
        &font(),
    );
    assert_eq!(s.debug_focus(), "Footer(0)");
}

#[test]
fn buttons_run_their_actions_with_the_inputs_values() {
    let f = font();
    let mut s = form_screen();
    // Into the text box, typing at its end; the checkbox off; the cycle on by one.
    tab(&mut s, 2);
    for c in "ex".chars() {
        s.event(UiEvent::Char(c), &f);
    }
    tab(&mut s, 1);
    assert_eq!(s.event(key(scancode::SPACE), &f), [Outcome::Click]);
    tab(&mut s, 1);
    s.event(key(scancode::RETURN), &f);
    // The slider: Tab let it take the arrows; one step right is a tenth of the way
    // (its width less the handle's), which rounds to the next step from 3.
    tab(&mut s, 1);
    for _ in 0..20 {
        s.event(key(scancode::RIGHT), &f);
    }
    let values = s.values();
    assert_eq!(values[0].1, Value::Text("Alex".into()));
    assert_eq!(
        values[1].1,
        Value::Boolean {
            on: false,
            text: "false".into()
        }
    );
    assert_eq!(values[2].1, Value::Plain("c".into()));
    let Value::Number { value, .. } = values[3].1 else {
        panic!()
    };
    assert_eq!(value, 4.0);
    tab(&mut s, 1);
    let out = s.event(key(scancode::RETURN), &f);
    let Outcome::Run(
        Some(ClickEvent::Custom {
            id,
            payload: Some(Tag::Compound(p)),
        }),
        AfterAction::Close,
    ) = &out[1]
    else {
        panic!("{out:?}")
    };
    assert_eq!(id, "t:send");
    assert_eq!(p.get("name"), Some(&Tag::String("Alex".into())));
    assert_eq!(p.get("ok"), Some(&Tag::Byte(0)));
    assert_eq!(p.get("n"), Some(&Tag::Float(4.0)));
    tab(&mut s, 1);
    let out = s.event(key(scancode::SPACE), &f);
    assert_eq!(
        out[1],
        Outcome::Run(
            Some(ClickEvent::RunCommand("say Alex false c 4".into())),
            AfterAction::Close
        )
    );
    // Escape: the exit button's action, then close.
    let out = s.event(key(scancode::ESCAPE), &f);
    assert!(
        matches!(&out[0], Outcome::Close(Some(ClickEvent::Custom { id, .. })) if id == "t:back")
    );
}

#[test]
fn the_mouse_presses_what_it_is_over() {
    let f = font();
    let mut s = form_screen();
    let r = rect(&s, "List(0)");
    let (x, y) = (f64::from(r[0] + 2), f64::from(r[1] + 2));
    let out = s.event(
        UiEvent::Press {
            x,
            y,
            button: 1,
            shift: false,
        },
        &f,
    );
    assert!(matches!(
        &out[1],
        Outcome::Run(Some(ClickEvent::Custom { .. }), _)
    ));
    assert_eq!(s.debug_focus(), "List(0)");
    // The right button presses nothing; neither does a press beside every widget.
    assert!(
        s.event(
            UiEvent::Press {
                x,
                y,
                button: 3,
                shift: false
            },
            &f
        )
        .is_empty()
    );
    assert!(
        s.event(
            UiEvent::Press {
                x: 1.0,
                y: 150.0,
                button: 1,
                shift: false
            },
            &f
        )
        .is_empty()
    );
    // Shift and a press on the cycle button: one back.
    let r = rect(&s, "Input(2)");
    s.event(
        UiEvent::Press {
            x: f64::from(r[0] + 1),
            y: f64::from(r[1] + 1),
            button: 1,
            shift: true,
        },
        &f,
    );
    assert_eq!(s.values()[2].1, Value::Plain("a".into()));
    // A slider follows the pointer: its left end (and past it) is the range's start.
    let r = rect(&s, "Input(3)");
    s.event(
        UiEvent::Press {
            x: f64::from(r[0]),
            y: f64::from(r[1] + 1),
            button: 1,
            shift: false,
        },
        &f,
    );
    s.event(
        UiEvent::Moved {
            x: f64::from(r[0] - 50),
            y: f64::from(r[1] + 1),
        },
        &f,
    );
    assert!(matches!(s.values()[3].1, Value::Number { value, .. } if value == 0.0));
    assert_eq!(
        s.event(
            UiEvent::Release {
                x: 0.0,
                y: 0.0,
                button: 1
            },
            &f
        ),
        [Outcome::Click]
    );
}

#[test]
fn a_dialog_that_may_not_close_with_escape_stays() {
    let f = font();
    let mut s = screen(dialog(serde_json::json!({
        "type": "notice", "title": "T", "can_close_with_escape": false
    })));
    assert!(s.event(key(scancode::ESCAPE), &f).is_empty());
    assert!(!s.closes_on_escape());
}

#[test]
fn a_long_body_scrolls_within_its_room() {
    let f = font();
    let messages: Vec<serde_json::Value> = (0..12)
        .map(|_| serde_json::json!({"type": "plain_message", "contents": "x", "width": 50}))
        .collect();
    let mut s = screen(dialog(
        serde_json::json!({"type": "notice", "title": "T", "body": messages}),
    ));
    // Twelve of 17 units, ten apart: 194 units, in 300 - 33 - 33 = 234... fits; a
    // smaller screen does not.
    s.layout([400, 200], &f, &lang());
    let first = rect(&s, "Message(0)");
    s.event(
        UiEvent::Scroll {
            x: 200.0,
            y: 100.0,
            amount: -2.0,
        },
        &f,
    );
    assert_eq!(rect(&s, "Message(0)")[1], first[1] - 20);
    // No further than the content's end, no higher than its top.
    s.event(
        UiEvent::Scroll {
            x: 200.0,
            y: 100.0,
            amount: -100.0,
        },
        &f,
    );
    let max = 12 * 17 + 11 * 10 - (200 - 66);
    assert_eq!(rect(&s, "Message(0)")[1], first[1] - max);
    s.event(
        UiEvent::Scroll {
            x: 200.0,
            y: 100.0,
            amount: 100.0,
        },
        &f,
    );
    assert_eq!(rect(&s, "Message(0)")[1], first[1]);
    // Outside the body the wheel does nothing.
    s.event(
        UiEvent::Scroll {
            x: 5.0,
            y: 5.0,
            amount: -1.0,
        },
        &f,
    );
    assert_eq!(rect(&s, "Message(0)")[1], first[1]);
}

#[test]
fn the_waiting_screens_back_shows_after_a_second_and_works_after_five() {
    let f = font();
    let mut s = DialogScreen::new(ScreenKind::Waiting {
        since: Instant::now(),
    });
    s.layout([400, 300], &f, &lang());
    // Its button 200 wide, under the title, 30 below the header.
    assert_eq!(rect(&s, "Footer(0)"), [100, 63, 200, 20]);
    assert!(s.event(key(scancode::ESCAPE), &f).is_empty());
    let mut s = DialogScreen::new(ScreenKind::Waiting {
        since: Instant::now() - Duration::from_secs(6),
    });
    s.layout([400, 300], &f, &lang());
    assert_eq!(s.event(key(scancode::ESCAPE), &f), [Outcome::Back]);
}

#[test]
fn a_confirmation_stands_in_the_middle_with_its_buttons_sixteen_under() {
    let f = font();
    let mut s = DialogScreen::new(ScreenKind::Confirm {
        title: ruthenium_protocol::dialog::literal("Title"),
        message: ruthenium_protocol::dialog::literal("msg"),
        warning: None,
        buttons: vec![
            (ruthenium_protocol::dialog::literal("Yes"), 150),
            (ruthenium_protocol::dialog::literal("No"), 150),
        ],
    });
    s.layout([400, 300], &f, &lang());
    // Title 9, message 9, buttons 16 + 20, eight apart: 70 high, 304 wide.
    let (x0, y0) = ((400 - 304) / 2, (300 - 70) / 2);
    assert_eq!(rect(&s, "Title"), [x0 + (304 - 30) / 2, y0, 30, 9]);
    assert_eq!(
        rect(&s, "ConfirmText"),
        [x0 + (304 - 18) / 2, y0 + 17, 18, 9]
    );
    assert_eq!(rect(&s, "Footer(0)"), [x0, y0 + 34 + 16, 150, 20]);
    assert_eq!(rect(&s, "Footer(1)"), [x0 + 154, y0 + 50, 150, 20]);
    tab(&mut s, 2);
    assert_eq!(
        s.event(key(scancode::RETURN), &f),
        [Outcome::Click, Outcome::Pressed(1)]
    );
    assert_eq!(s.event(key(scancode::ESCAPE), &f), [Outcome::Escape]);
}

#[test]
fn drawing_clips_the_body_to_its_scissor() {
    let f = font();
    let sprites = HudSprites::with(7, |_| SpriteInfo {
        uv: [0.0, 0.0, 1.0, 1.0],
        width: 16,
        height: 16,
        scaling: ruthenium_assets::meta::GuiScaling::Stretch,
    });
    let mut s = form_screen();
    let mut layers = DialogLayers::default();
    let l = lang();
    s.draw(
        &mut layers,
        &DrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            millis: 0,
            background: Some(3),
        },
    );
    assert!(layers.shown);
    let all = layers.layers();
    // The background first, in tiles of 32 units.
    assert_eq!(all[0].layout.under.quads()[0].rect, [0.0, 0.0, 32.0, 32.0]);
    // The body's layer is clipped to the scroll container.
    let r = s.debug_scroll().unwrap();
    assert!(
        all.iter()
            .any(|l| l.clip == Some([r[0], r[1], r[0] + r[2], r[1] + r[3]]))
    );
}

#[test]
fn quads_are_clipped_with_their_texture() {
    let q = crate::Quad {
        rect: [0.0, 0.0, 10.0, 10.0],
        uv: [0.0, 0.0, 1.0, 1.0],
        color: !0,
        texture: 1,
        slant: [0.0; 2],
    };
    let c = clip_quad(&q, [5, 0, 20, 8]).unwrap();
    assert_eq!(c.rect, [5.0, 0.0, 10.0, 8.0]);
    assert_eq!(c.uv, [0.5, 0.0, 1.0, 0.8]);
    assert!(clip_quad(&q, [10, 0, 20, 20]).is_none());
    // A shape partly inside is kept whole; one wholly outside, not at all.
    let s = crate::Quad::shape(
        [[0.0, 0.0], [10.0, 0.0], [5.0, 10.0], [5.0, 10.0]],
        !0,
        [0xFF; 4],
    );
    assert_eq!(clip_quad(&s, [5, 0, 20, 8]), Some(s));
    assert!(clip_quad(&s, [10, 0, 20, 20]).is_none());
}

#[test]
fn a_multi_line_box_keeps_to_its_limits() {
    let f = font();
    // 20 units wide: three characters a line.
    let mut m = MultiField::new(20, 10, Some(3));
    m.set_value("abcdefg", &f);
    assert_eq!(m.lines().len(), 3);
    // What would make a fourth line is refused whole (`overflowsLineLimit`).
    m.insert("hijk", &f);
    assert_eq!(m.value(), "abcdefg");
    m.insert("hi", &f);
    assert_eq!(m.value(), "abcdefghi");
    // Past the character limit, only what fits goes in.
    let mut m = MultiField::new(200, 5, None);
    m.insert("abcdefg", &f);
    assert_eq!(m.value(), "abcde");
    let mut m = MultiField::new(200, 100, Some(2));
    m.insert("a", &f);
    m.key(Key::Enter, false, false, "", &f);
    m.insert("b", &f);
    m.key(Key::Enter, false, false, "", &f);
    assert_eq!(m.value(), "a\nb");
    m.key(Key::Up, false, false, "", &f);
    m.key(Key::Backspace, false, false, "", &f);
    assert_eq!(m.value(), "\nb");
    assert_eq!(
        m.key(Key::Copy, false, false, "", &f),
        (true, Some(String::new()))
    );
}
