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
            blur: 0,
            container_preview: None,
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
fn an_items_tooltip_shows_container_preview_while_it_is_on() {
    use ruthenium_sim::item::Stack;
    use ruthenium_sim::session::ItemTooltip;
    let f = font();
    // The slot sprite told apart by its texture coordinates.
    let sprites = HudSprites::with(7, |id| SpriteInfo {
        uv: [
            f32::from(u8::from(id.path() == "container/slot")),
            0.0,
            1.0,
            1.0,
        ],
        width: 18,
        height: 18,
        scaling: ruthenium_assets::meta::GuiScaling::Stretch,
    });
    let held = Stack {
        identity: 1,
        item: 1,
        count: 3,
        ..Stack::empty()
    };
    let mut slots = vec![Stack::empty(); 9];
    slots[2] = held;
    let line = |s: &str| Arc::new(Tag::String(s.into()));
    let tooltip = Arc::new(ItemTooltip {
        lines: vec![line("Box"), line("3 x Stone")],
        contents: Some(Arc::new(ruthenium_sim::tooltip::Contents {
            slots,
            columns: 9,
            lines: 1..2,
            ..Default::default()
        })),
        ..Default::default()
    });
    let l = lang();
    let slots_drawn = |preview| {
        let mut s = form_screen();
        s.pointer(2.0, 2.0);
        s.set_text_tooltip(Some(crate::hud::ChatTooltip::Item(tooltip.clone())));
        let mut layers = DialogLayers::default();
        let cx = DrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            millis: 0,
            background: Some(3),
            blur: 0,
            container_preview: preview,
        };
        s.draw(&mut layers, &cx);
        let all = layers.layers();
        let slots = all
            .iter()
            .flat_map(|l| l.layout.under.quads().iter().chain(l.layout.over.quads()))
            .filter(|q| q.uv[0] == 1.0)
            .count();
        let items: usize = all.iter().map(|l| l.layout.items.len()).sum();
        (slots, items)
    };
    // Off: the game's lines alone; on: a row of nine slots, the stone in one.
    assert_eq!(slots_drawn(None), (0, 0));
    let on = crate::hud::ContainerPreviewStyle::default();
    assert_eq!(slots_drawn(Some(on)), (9, 1));
}

#[test]
fn an_item_shows_until_it_is_wholly_outside_its_scissor() {
    let clip = [10, 20, 50, 60];
    for (at, shows) in [
        ([10, 20], true),
        ([-5, 5], true),
        ([49, 59], true),
        ([-6, 20], false),
        ([10, 4], false),
        ([50, 20], false),
        ([10, 60], false),
    ] {
        assert_eq!(super::item_shows(at, clip), shows, "{at:?}");
    }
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

/// A plain message's body text finds under the pointer what vanilla's finds
/// (`DialogTextHitsGolden.java`: its `FocusableTextWidget`, wrapped and centred, asked as a
/// click and as the hover scan ask), with the chat's golden font and generator.
#[test]
fn the_body_text_finds_what_vanillas_widget_finds() {
    use crate::hud::ChatFind;
    use crate::hud::chat_hits::tests::{CHARS, Gen, fnv, font as golden_font, run_of};
    let f = golden_font();
    let mut wrong = Vec::new();
    for (case, want) in super::text_hits_golden::DIALOG_TEXT_HITS_GOLDEN
        .iter()
        .enumerate()
    {
        let mut g = Gen((case as u64).wrapping_mul(7919).wrapping_add(17));
        let max_width = 20 + g.next(101) as i32;
        let (gx, gy) = (g.next(50) as i32, g.next(50) as i32);
        let mut extra = Vec::new();
        for r in 0..1 + g.next(6) {
            let len = 1 + g.next(6);
            let text: String = (0..len).map(|_| CHARS[g.next(12) as usize]).collect();
            let mut run = serde_json::json!({"text": text});
            for key in ["bold", "italic", "underlined", "strikethrough"] {
                let n = match key {
                    "bold" | "italic" => 4,
                    "underlined" => 5,
                    _ => 6,
                };
                if g.next(n) == 0 {
                    run[key] = true.into();
                }
            }
            if g.next(8) == 0 {
                run["shadow_color"] = 0.into();
            }
            let id = format!("r{r}");
            if g.next(2) == 0 {
                run["click_event"] =
                    serde_json::json!({"action": "copy_to_clipboard", "value": id});
            }
            if g.next(2) == 0 {
                run["hover_event"] = serde_json::json!({"action": "show_text", "value": id});
            }
            if g.next(3) == 0 {
                run["insertion"] = id.into();
            }
            extra.push(run);
        }
        let d = dialog(serde_json::json!({
            "type": "notice", "title": "t",
            "body": {"type": "plain_message", "contents": {"text": "", "extra": extra}, "width": max_width},
        }));
        let mut s = DialogScreen::new(ScreenKind::Dialog {
            dialog: d,
            list: Vec::new(),
            items: Vec::new(),
        });
        s.layout([400, 2000], &f, &lang());
        let [x, y, w, h] = rect(&s, "Message(0)");
        assert_eq!(w, max_width);
        let lines = (h - 8) / 9;
        let mut hash = 0xCBF29CE484222325u64;
        fnv(&mut hash, lines as u32);
        for py in gy - 3..=gy + 9 * lines + 11 {
            for px in gx - 3..=gx + max_width + 3 {
                let at = (f64::from(px - gx + x), f64::from(py - gy + y));
                for what in [ChatFind::Click { insertions: false }, ChatFind::Hover] {
                    let found = s.debug_text_at(at, what).map_or(-1, |a| run_of(a) as i32);
                    fnv(&mut hash, found as u32);
                }
            }
        }
        if hash != *want {
            wrong.push(case);
        }
    }
    assert!(wrong.is_empty(), "{} cases differ: {wrong:?}", wrong.len());
}

/// A plain message whose second run runs a command and says something under the pointer.
fn linked(after: &str) -> DialogScreen {
    screen(dialog(serde_json::json!({
        "type": "notice", "title": "t", "after_action": after, "pause": false,
        "body": {"type": "plain_message", "contents": {"text": "", "extra": [
            {"text": "plain "},
            {"text": "link", "click_event": {"action": "run_command", "command": "say hi"},
             "hover_event": {"action": "show_text", "value": "tip"}}
        ]}},
    })))
}

fn press(s: &mut DialogScreen, (x, y): (i32, i32)) -> Vec<Outcome> {
    let press = UiEvent::Press {
        x: f64::from(x),
        y: f64::from(y),
        button: 1,
        shift: false,
    };
    s.event(press, &font())
}

#[test]
fn a_click_on_the_body_text_runs_its_event_as_the_dialogs_action() {
    let mut s = linked("close");
    // "plain link": 34 + 24 units, centred in the 200 wide widget, under its padding.
    let [x, y, w, _] = rect(&s, "Message(0)");
    assert_eq!(w, 200);
    let left = x + 100 - 58 / 2;
    let link = (left + 34 + 10, y + 4 + 4);
    // (No click sound: `AbstractStringWidget.onClick` plays none.)
    let run = |after| {
        vec![Outcome::Run(
            Some(ClickEvent::RunCommand("say hi".into())),
            after,
        )]
    };
    assert_eq!(press(&mut s, link), run(AfterAction::Close));
    // The plain run, the widget beside the text and the line under it do nothing.
    assert_eq!(press(&mut s, (left + 10, y + 8)), []);
    assert_eq!(press(&mut s, (x + 2, y + 8)), []);
    assert_eq!(press(&mut s, (link.0, y + 4 + 10)), []);
    // The dialog's after action goes with it.
    for (name, after) in [
        ("none", AfterAction::None),
        ("wait_for_response", AfterAction::WaitForResponse),
    ] {
        let mut s = linked(name);
        assert_eq!(press(&mut s, link), run(after), "{name}");
    }
    // The pointer over it: its hover event; over the plain run, none.
    s.pointer(f64::from(link.0), f64::from(link.1));
    assert!(s.text_hover().is_some_and(|a| a.hover.is_some()));
    s.pointer(f64::from(left + 10), f64::from(y + 8));
    assert_eq!(s.text_hover(), None);
}

#[test]
fn the_focused_body_text_runs_its_first_click_on_enter() {
    let f = font();
    let mut s = linked("close");
    let mut n = 0;
    while s.debug_focus() != "Message(0)" {
        tab(&mut s, 1);
        n += 1;
        assert!(n < 10, "never focused: {}", s.debug_focus());
    }
    let run = vec![Outcome::Run(
        Some(ClickEvent::RunCommand("say hi".into())),
        AfterAction::Close,
    )];
    assert_eq!(s.event(key(scancode::RETURN), &f), run);
    assert_eq!(s.event(key(scancode::SPACE), &f), run);
    // A body text with no click event takes no key.
    let mut s = screen(dialog(serde_json::json!({
        "type": "notice", "title": "t",
        "body": {"type": "plain_message", "contents": "plain"},
    })));
    while s.debug_focus() != "Message(0)" {
        tab(&mut s, 1);
    }
    assert!(
        !s.event(key(scancode::RETURN), &f)
            .iter()
            .any(|o| matches!(o, Outcome::Run(..)))
    );
}

#[test]
fn the_screen_says_how_far_to_blur_under_it() {
    let sprites = HudSprites::with(7, |_| SpriteInfo {
        uv: [0.0, 0.0, 1.0, 1.0],
        width: 16,
        height: 16,
        scaling: ruthenium_assets::meta::GuiScaling::Stretch,
    });
    let (f, l) = (font(), lang());
    let mut s = linked("close");
    let mut layers = DialogLayers::default();
    for blur in [5, 0] {
        let cx = DrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            millis: 0,
            background: Some(3),
            blur,
            container_preview: None,
        };
        s.draw(&mut layers, &cx);
        assert_eq!(layers.blur, blur);
    }
}

#[test]
fn a_long_label_scrolls_to_its_end_and_back() {
    // At least three seconds there and back, from its end (a whole pixel is cut to).
    let at = |millis| super::scrolled(4, millis);
    assert_eq!(
        [at(0), at(600), at(900), at(1500), at(3000)],
        [4, 2, 1, 0, 4]
    );
    // Half a second a pixel otherwise.
    let at = |millis| super::scrolled(20, millis);
    assert_eq!([at(0), at(5000), at(10_000)], [20, 0, 20]);
}

#[test]
fn a_scrolled_body_text_is_found_where_it_is_drawn() {
    let f = font();
    let link = serde_json::json!({"text": "link",
        "click_event": {"action": "run_command", "command": "say hi"},
        "hover_event": {"action": "show_text", "value": "tip"}});
    let messages: Vec<serde_json::Value> = (0..12)
        .map(|_| serde_json::json!({"type": "plain_message", "contents": link, "width": 50}))
        .collect();
    let mut s = screen(dialog(serde_json::json!({
        "type": "notice", "title": "T", "body": messages, "pause": false,
    })));
    s.layout([400, 200], &f, &lang());
    let scroll = UiEvent::Scroll {
        x: 200.0,
        y: 100.0,
        amount: -3.0,
    };
    s.event(scroll, &f);
    // "link" (24 units) in the middle of each 50 wide text, as drawn after the scroll.
    let on = |s: &DialogScreen, part: &str| {
        let [x, y, ..] = rect(s, part);
        (x + 13 + 4, y + 4 + 4)
    };
    let at = on(&s, "Message(2)");
    let run = vec![Outcome::Run(
        Some(ClickEvent::RunCommand("say hi".into())),
        AfterAction::Close,
    )];
    assert_eq!(press(&mut s, at), run);
    s.pointer(f64::from(at.0), f64::from(at.1));
    assert!(s.text_hover().is_some());
    // The first is scrolled out of the body's room, under the header: not hovered there.
    let at = on(&s, "Message(0)");
    assert!(at.1 < s.debug_scroll().unwrap()[1]);
    s.pointer(f64::from(at.0), f64::from(at.1));
    assert_eq!(s.text_hover(), None);
}
