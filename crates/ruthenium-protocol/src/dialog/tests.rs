use super::*;
use serde_json::{Value as Json, json};

/// A tag as a server's NBT would have it: booleans as bytes, whole numbers as ints,
/// others as floats.
fn tag(v: &Json) -> Tag {
    match v {
        Json::Null => Tag::String(String::new()),
        Json::Bool(b) => Tag::Byte(i8::from(*b)),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Tag::Int(i as i32),
            None => Tag::Float(n.as_f64().unwrap() as f32),
        },
        Json::String(s) => Tag::String(s.clone()),
        Json::Array(a) => Tag::List(a.iter().map(tag).collect()),
        Json::Object(o) => {
            let mut c = Compound::new();
            for (k, v) in o {
                c.put(k, tag(v));
            }
            Tag::Compound(c)
        }
    }
}

fn dialog(v: Json) -> Res<Dialog> {
    Dialog::from_tag(&tag(&v))
}

fn lit(s: &str) -> Text {
    literal(s)
}

#[test]
fn a_notice_takes_the_codecs_defaults() {
    let d = dialog(json!({"type": "notice", "title": "Hi"})).unwrap();
    assert_eq!(d.common.title, lit("Hi"));
    assert_eq!(d.common.external_title(), &lit("Hi"));
    assert!(d.common.can_close_with_escape && d.common.pause);
    assert_eq!(d.common.after_action, AfterAction::Close);
    assert!(d.common.body.is_empty() && d.common.inputs.is_empty());
    // `NoticeDialog.DEFAULT_ACTION`: "OK", 150 wide, doing nothing.
    let Kind::Notice { action } = &d.kind else {
        panic!()
    };
    assert_eq!(action.label, translatable("gui.ok"));
    assert_eq!(
        (
            action.width,
            action.tooltip.is_none(),
            action.action.is_none()
        ),
        (150, true, true)
    );
    assert_eq!(d.on_cancel(), None);
    assert_eq!(d.main_actions().len(), 1);
}

#[test]
fn every_type_is_read_with_its_fields() {
    let d = dialog(json!({
        "type": "minecraft:confirmation", "title": {"text": "Sure?"},
        "external_title": "Ask", "can_close_with_escape": false, "pause": false,
        "after_action": "none",
        "yes": {"label": "Yes", "tooltip": "do it", "width": 100,
                "action": {"type": "run_command", "command": "/say hi"}},
        "no": {"label": "No", "action": {"type": "custom", "id": "test:no", "payload": {"a": 1}}}
    }))
    .unwrap();
    assert_eq!(d.common.external_title(), &lit("Ask"));
    assert!(!d.common.can_close_with_escape && !d.common.pause);
    assert_eq!(d.common.after_action, AfterAction::None);
    let Kind::Confirmation { yes, no } = &d.kind else {
        panic!()
    };
    assert_eq!((yes.width, no.width), (100, 150));
    assert_eq!(yes.tooltip, Some(lit("do it")));
    assert_eq!(
        yes.action,
        Some(Action::Click(ClickEvent::RunCommand("/say hi".into())))
    );
    // Escape runs "no".
    assert!(matches!(
        d.on_cancel(),
        Some(Action::Click(ClickEvent::Custom { id, payload: Some(_) })) if id == "test:no"
    ));

    let d = dialog(json!({
        "type": "multi_action", "title": "M",
        "actions": [{"label": "a"}, {"label": "b"}, {"label": "c"}],
        "exit_action": {"label": "Back", "action": {"type": "copy_to_clipboard", "value": "x"}}
    }))
    .unwrap();
    let Kind::MultiAction {
        actions,
        exit,
        columns,
    } = &d.kind
    else {
        panic!()
    };
    assert_eq!((actions.len(), *columns), (3, 2));
    assert_eq!(exit.as_ref().unwrap().label, lit("Back"));
    assert_eq!(
        d.on_cancel(),
        Some(&Action::Click(ClickEvent::CopyToClipboard("x".into())))
    );

    let d =
        dialog(json!({"type": "server_links", "title": "L", "columns": 1, "button_width": 310}))
            .unwrap();
    assert_eq!(
        d.kind,
        Kind::ServerLinks {
            exit: None,
            columns: 1,
            button_width: 310
        }
    );

    let d =
        dialog(json!({"type": "dialog_list", "title": "D", "dialogs": "#minecraft:quick_actions"}))
            .unwrap();
    let Kind::DialogList {
        dialogs,
        columns,
        button_width,
        ..
    } = &d.kind
    else {
        panic!()
    };
    assert_eq!(dialogs, &DialogSet::Tag("minecraft:quick_actions".into()));
    assert_eq!((*columns, *button_width), (2, 150));
    // A list of holders, ids and inline dialogs, or one alone.
    let d = dialog(json!({"type": "dialog_list", "title": "D",
        "dialogs": ["custom_options", {"type": "notice", "title": "in"}]}))
    .unwrap();
    let Kind::DialogList {
        dialogs: DialogSet::List(l),
        ..
    } = &d.kind
    else {
        panic!()
    };
    assert_eq!(l[0], DialogRef::Id("minecraft:custom_options".into()));
    assert!(matches!(&l[1], DialogRef::Inline(d) if d.common.title == lit("in")));
    let d = dialog(json!({"type": "dialog_list", "title": "D", "dialogs": "a:b"})).unwrap();
    assert!(
        matches!(&d.kind, Kind::DialogList { dialogs: DialogSet::List(l), .. } if l.len() == 1)
    );
}

#[test]
fn bodies_and_inputs_take_their_defaults() {
    let d = dialog(json!({
        "type": "notice", "title": "T",
        "body": {"type": "plain_message", "contents": "one body alone"},
        "inputs": [
            {"type": "text", "key": "name", "label": "Name"},
            {"type": "text", "key": "bio", "label": "Bio", "label_visible": false,
             "initial": "hi", "max_length": 64, "width": 300, "multiline": {"max_lines": 3}},
            {"type": "boolean", "key": "ok", "label": "OK?"},
            {"type": "single_option", "key": "pick", "label": "Pick",
             "options": ["a", {"id": "b", "display": "Bee", "initial": true}]},
            {"type": "number_range", "key": "n", "label": "N", "start": 0, "end": 10}
        ]
    }))
    .unwrap();
    assert_eq!(
        d.common.body,
        [Body::Message(Message {
            contents: lit("one body alone"),
            width: 200
        })]
    );
    let c: Vec<&Control> = d.common.inputs.iter().map(|i| &i.control).collect();
    assert_eq!(
        c[0],
        &Control::Text {
            width: 200,
            label: lit("Name"),
            label_visible: true,
            initial: String::new(),
            max_length: 32,
            multiline: None
        }
    );
    let Control::Text {
        multiline: Some(m),
        width,
        max_length,
        ..
    } = c[1]
    else {
        panic!()
    };
    assert_eq!((*width, *max_length), (300, 64));
    // Nine units a line and eight more; four lines when not limited; 512 at most.
    assert_eq!(m.box_height(), 35);
    assert_eq!(
        Multiline {
            max_lines: None,
            height: None
        }
        .box_height(),
        44
    );
    assert_eq!(
        Multiline {
            max_lines: Some(1000),
            height: None
        }
        .box_height(),
        512
    );
    assert_eq!(
        Multiline {
            max_lines: Some(3),
            height: Some(20)
        }
        .box_height(),
        20
    );
    assert_eq!(
        c[2],
        &Control::Boolean {
            label: lit("OK?"),
            initial: false,
            on_true: "true".into(),
            on_false: "false".into()
        }
    );
    let Control::SingleOption {
        options,
        width,
        label_visible,
        ..
    } = c[3]
    else {
        panic!()
    };
    assert_eq!((*width, *label_visible), (200, true));
    assert_eq!(
        options[0],
        OptionEntry {
            id: "a".into(),
            display: None,
            initial: false
        }
    );
    assert!(options[1].initial && options[1].display == Some(lit("Bee")));
    let Control::NumberRange {
        label_format,
        range,
        width,
        ..
    } = c[4]
    else {
        panic!()
    };
    assert_eq!(
        (label_format.as_str(), *width),
        ("options.generic_value", 200)
    );
    assert_eq!(
        *range,
        Range {
            start: 0.0,
            end: 10.0,
            initial: None,
            step: None
        }
    );

    let d = dialog(json!({"type": "notice", "title": "T", "body": [
        {"type": "item", "item": "stone"},
        {"type": "item", "item": {"id": "minecraft:diamond", "count": 5, "components": {"minecraft:rarity": "epic"}},
         "description": "shiny", "show_decorations": false, "width": 32, "height": 40},
        {"type": "item", "item": "apple", "description": {"contents": "red", "width": 80}}
    ]}))
    .unwrap();
    let Body::Item {
        item,
        description,
        show_decorations,
        show_tooltip,
        width,
        height,
    } = &d.common.body[0]
    else {
        panic!()
    };
    assert_eq!(
        (item.id.as_str(), item.count, item.components.is_none()),
        ("minecraft:stone", 1, true)
    );
    assert_eq!(
        (
            description,
            *show_decorations,
            *show_tooltip,
            *width,
            *height
        ),
        (&None, true, true, 16, 16)
    );
    let Body::Item {
        item,
        description,
        show_decorations,
        width,
        height,
        ..
    } = &d.common.body[1]
    else {
        panic!()
    };
    assert_eq!(
        (item.count, *show_decorations, *width, *height),
        (5, false, 32, 40)
    );
    assert!(item.components.is_some());
    assert_eq!(
        description,
        &Some(Message {
            contents: lit("shiny"),
            width: 200
        })
    );
    let Body::Item { description, .. } = &d.common.body[2] else {
        panic!()
    };
    assert_eq!(
        description,
        &Some(Message {
            contents: lit("red"),
            width: 80
        })
    );
}

#[test]
fn what_vanilla_refuses_is_refused() {
    let bad = [
        // A pausing dialog must unpause after an action.
        json!({"type": "notice", "title": "T", "after_action": "none"}),
        json!({"type": "notice", "title": "T", "after_action": "later"}),
        json!({"type": "notice"}),
        json!({"type": "nope", "title": "T"}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "width": 0}}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "width": 1025}}),
        json!({"type": "multi_action", "title": "T", "actions": []}),
        json!({"type": "multi_action", "title": "T", "actions": [{"label": "a"}], "columns": 0}),
        json!({"type": "confirmation", "title": "T", "yes": {"label": "y"}}),
        json!({"type": "notice", "title": "T", "body": {"type": "item", "item": "stone", "width": 257}}),
        json!({"type": "notice", "title": "T", "body": {"type": "item", "item": {"id": "stone", "count": 100}}}),
        json!({"type": "notice", "title": "T", "body": {"type": "item", "item": "air"}}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "text", "key": "a b", "label": "x"}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "text", "key": "a", "label": "x", "initial": "toolong", "max_length": 3}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "text", "key": "a", "label": "x", "multiline": {"height": 513}}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "single_option", "key": "a", "label": "x", "options": []}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "single_option", "key": "a", "label": "x",
            "options": [{"id": "a", "initial": true}, {"id": "b", "initial": true}]}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "number_range", "key": "a", "label": "x",
            "start": 0, "end": 10, "initial": 11}]}),
        json!({"type": "notice", "title": "T", "inputs": [{"type": "number_range", "key": "a", "label": "x",
            "start": 0, "end": 10, "step": 0}]}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "action": {"type": "open_url", "url": "file:///etc/passwd"}}}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "action": {"type": "open_file", "path": "a"}}}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "action": {"type": "run_command", "command": "say \u{a7}c"}}}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "action": {"type": "change_page", "page": 0}}}),
        json!({"type": "notice", "title": "T", "action": {"label": "x", "action": {"type": "dynamic/run_command", "template": "no variables"}}}),
    ];
    for b in bad {
        assert!(dialog(b.clone()).is_err(), "{b}");
    }
    // A reversed range takes its initial value between the ends either way.
    assert!(
        dialog(
            json!({"type": "notice", "title": "T", "inputs": [{"type": "number_range",
        "key": "a", "label": "x", "start": 10, "end": 0, "initial": 3}]})
        )
        .is_ok()
    );
    // A pause that is off may stay.
    assert!(
        dialog(json!({"type": "notice", "title": "T", "pause": false, "after_action": "none"}))
            .is_ok()
    );
}

#[test]
fn templates_read_and_fill_as_vanilla_s() {
    let t = Template::parse("say $(a) and $(b_2)!").unwrap();
    let v = |k: &str| match k {
        "a" => Some("one".to_owned()),
        _ => None,
    };
    assert_eq!(t.instantiate(v), "say one and !");
    assert_eq!(
        Template::parse("$(x)")
            .unwrap()
            .instantiate(|_| Some("y".into())),
        "y"
    );
    // A lone dollar sign is text.
    assert_eq!(
        Template::parse("$5 $(x) $")
            .unwrap()
            .instantiate(|_| Some("y".into())),
        "$5 y $"
    );
    assert!(Template::parse("no vars").is_err());
    assert!(Template::parse("$(unterminated").is_err());
    assert!(Template::parse("$(bad name)").is_err());
    // An empty name is a valid one.
    assert_eq!(
        Template::parse("a$()b")
            .unwrap()
            .instantiate(|_| Some("-".into())),
        "a-b"
    );
}

#[test]
fn text_is_escaped_as_an_nbt_string_without_quotes() {
    assert_eq!(
        escape_without_quotes(r#"a "b" 'c' \d"#),
        r#"a \"b\" \'c\' \\d"#
    );
    assert_eq!(
        escape_without_quotes("1\n2\t3\r\u{8}\u{c}\u{1}\u{1f}é"),
        "1\\n2\\t3\\r\\b\\f\\x01\\x1fé"
    );
}

#[test]
fn actions_make_their_click_events_of_the_values() {
    let values = vec![
        ("name".to_owned(), Value::Text("Bob \"B\"".into())),
        (
            "ok".to_owned(),
            Value::Boolean {
                on: true,
                text: "yes".into(),
            },
        ),
        (
            "n".to_owned(),
            Value::Number {
                value: 2.5,
                text: "2.5".into(),
            },
        ),
        ("pick".to_owned(), Value::Plain("b".into())),
    ];
    let run =
        Action::RunTemplate(Template::parse("say $(name) $(ok) $(n) $(pick) $(none)").unwrap());
    assert_eq!(
        run.click_event(&values),
        ClickEvent::RunCommand(r#"say Bob \"B\" yes 2.5 b "#.into())
    );
    let mut additions = Compound::new();
    additions.put("extra", Tag::Int(1));
    additions.put("name", Tag::String("overwritten".into()));
    let custom = Action::CustomAll {
        id: "a:b".into(),
        additions: Some(additions),
    };
    let ClickEvent::Custom {
        id,
        payload: Some(Tag::Compound(p)),
    } = custom.click_event(&values)
    else {
        panic!()
    };
    assert_eq!(id, "a:b");
    assert_eq!(p.get("extra"), Some(&Tag::Int(1)));
    assert_eq!(p.get("name"), Some(&Tag::String("Bob \"B\"".into())));
    assert_eq!(p.get("ok"), Some(&Tag::Byte(1)));
    assert_eq!(p.get("n"), Some(&Tag::Float(2.5)));
    assert_eq!(p.get("pick"), Some(&Tag::String("b".into())));
    // No additions: only the values.
    let ClickEvent::Custom {
        payload: Some(Tag::Compound(p)),
        ..
    } = (Action::CustomAll {
        id: "a:b".into(),
        additions: None,
    })
    .click_event(&[])
    else {
        panic!()
    };
    assert!(p.is_empty());
}

#[test]
fn sliders_snap_to_steps_from_the_initial_value() {
    let r = Range {
        start: 0.0,
        end: 10.0,
        initial: None,
        step: None,
    };
    assert_eq!(r.initial_slider(), 0.5);
    assert_eq!(r.scaled(0.25), 2.5);
    let r = Range {
        start: 0.0,
        end: 10.0,
        initial: Some(1.0),
        step: Some(3.0),
    };
    assert_eq!(r.initial_slider(), 0.1);
    // 1, 4, 7, 10: steps from the initial value.
    assert_eq!(r.scaled(0.0), 1.0 - 0.0 * 3.0);
    assert_eq!(r.scaled(0.5), 4.0);
    assert_eq!(r.scaled(0.6), 7.0);
    let r = Range {
        start: 0.0,
        end: 10.0,
        initial: Some(2.0),
        step: Some(3.0),
    };
    // 11 would leave the range: one step back.
    assert_eq!(r.scaled(1.0), 8.0);
    // -1 too.
    assert_eq!(r.scaled(0.0), 2.0);
    let flat = Range {
        start: 5.0,
        end: 5.0,
        initial: None,
        step: None,
    };
    assert_eq!((flat.initial_slider(), flat.scaled(0.3)), (0.5, 5.0));
    assert_eq!(number_text(3.0), "3");
    assert_eq!(number_text(-2.0), "-2");
    assert_eq!(number_text(2.5), "2.5");
    assert_eq!(number_text(0.1), "0.1");
    assert_eq!(java_float_string(1.0e10), "1.0E10");
    assert_eq!(java_float_string(1.5e-5), "1.5E-5");
    assert_eq!(java_float_string(12345678.0), "1.2345678E7");
    assert_eq!(java_float_string(0.001), "0.001");
}

#[test]
fn holders_and_links_are_read_off_the_wire() {
    let mut nbt = Vec::new();
    crate::nbt::write_network(&mut nbt, &tag(&json!({"type": "notice", "title": "x"}))).unwrap();
    let mut bytes = vec![0];
    bytes.extend_from_slice(&nbt);
    let mut r = Reader::new(&bytes);
    assert!(matches!(read_holder(&mut r).unwrap(), Shown::Inline(d) if d.common.title == lit("x")));
    r.finish().unwrap();
    let mut r = Reader::new(&[3]);
    assert_eq!(read_holder(&mut r).unwrap(), Shown::Registry(2));
    // A dialog vanilla would refuse is read, and not shown.
    let mut nbt = Vec::new();
    crate::nbt::write_network(&mut nbt, &tag(&json!({"type": "notice"}))).unwrap();
    let mut r = Reader::new(&nbt);
    assert!(matches!(read_inline(&mut r).unwrap(), Shown::Unreadable(_)));

    // A known kind (and one out of range: the first), then one with its own name.
    let mut b = vec![3, 1, 6];
    wire::write_string(&mut b, "https://example.com");
    b.extend_from_slice(&[1, 40]);
    wire::write_string(&mut b, "http://a");
    b.push(0);
    crate::nbt::write_network(&mut b, &Tag::String("Shop".into())).unwrap();
    wire::write_string(&mut b, "ftp://nope");
    let mut r = Reader::new(&b);
    let links = read_server_links(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(links[0].name(), translatable("known_server_link.website"));
    assert_eq!(
        links[1].name(),
        translatable("known_server_link.report_bug")
    );
    assert_eq!(links[2].name(), lit("Shop"));
    let trusted = trusted_links(links);
    assert_eq!(trusted.len(), 2);
}

#[test]
fn custom_click_actions_are_written_with_their_payload_behind_its_length() {
    let mut out = Vec::new();
    write_custom_click_action(&mut out, "test:x", None).unwrap();
    let mut expect = Vec::new();
    wire::write_string(&mut expect, "test:x");
    expect.extend_from_slice(&[1, 0]);
    assert_eq!(out, expect);
    let mut out = Vec::new();
    write_custom_click_action(&mut out, "x", Some(&Tag::Byte(1))).unwrap();
    let mut expect = Vec::new();
    wire::write_string(&mut expect, "minecraft:x");
    expect.extend_from_slice(&[2, 1, 1]);
    assert_eq!(out, expect);
    // Too large: not sent.
    let big = Tag::String("a".repeat(70_000));
    assert!(write_custom_click_action(&mut Vec::new(), "x", Some(&big)).is_none());
}

#[test]
fn only_http_and_https_links_are_taken() {
    assert!(untrusted_uri("https://example.com/a?b=c").is_some());
    assert!(untrusted_uri("HTTP://example.com").is_some());
    assert!(untrusted_uri("example.com").is_none());
    assert!(untrusted_uri("file:///etc").is_none());
    assert!(untrusted_uri("javascript:alert(1)").is_none());
    assert!(untrusted_uri("https://a b").is_none());
}
