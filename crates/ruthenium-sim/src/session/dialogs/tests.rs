use super::*;
use crate::command::{CommandCheck, check_unattended};
use ruthenium_protocol::commands::{CommandNode, NodeKind};
use serde_json::json;

fn notice(title: &str) -> serde_json::Value {
    json!({"type": "minecraft:notice", "title": title})
}

fn list(tag: &str, title: &str) -> serde_json::Value {
    json!({"type": "minecraft:dialog_list", "title": title, "dialogs": format!("#{tag}")})
}

fn entry(id: &str, def: Option<serde_json::Value>) -> RegistryEntry {
    RegistryEntry {
        id: id.into(),
        data: def.as_ref().map(crate::item::json_to_tag),
    }
}

/// A registry as a server sends it: the test's own dialogs in full, vanilla's named only
/// (their definitions are the game's own).
fn context(pause: &[i32], quick: &[i32], links: usize) -> DialogContext {
    let registries = vec![(
        DIALOG.to_owned(),
        vec![
            entry("test:a", Some(notice("A"))),
            entry("test:b", Some(notice("B"))),
            entry("minecraft:custom_options", None),
            entry("minecraft:quick_actions", None),
            entry("minecraft:server_links", None),
            entry("test:broken", Some(json!({"type": "minecraft:notice"}))),
        ],
    )];
    let mut local = LocalRegistries::new();
    local.entry(DIALOG.into()).or_default().extend([
        (
            "minecraft:custom_options".to_owned(),
            list(PAUSE_SCREEN_ADDITIONS, "custom"),
        ),
        (
            "minecraft:quick_actions".to_owned(),
            list(QUICK_ACTIONS, "quick"),
        ),
        (
            "minecraft:server_links".to_owned(),
            json!({"type": "minecraft:server_links", "title": "links"}),
        ),
    ]);
    let mut tags = Vec::new();
    if !pause.is_empty() || !quick.is_empty() {
        tags.push(RegistryTags {
            registry: DIALOG.into(),
            tags: vec![
                (PAUSE_SCREEN_ADDITIONS.into(), pause.to_vec()),
                (QUICK_ACTIONS.into(), quick.to_vec()),
            ],
        });
    }
    let links = (0..links)
        .map(|_| ServerLink {
            kind: dialog::LinkKind::Known(6),
            link: "https://example.com".into(),
        })
        .collect();
    DialogContext::resolve(&registries, &tags, &local, links)
}

fn title(d: Option<Arc<Dialog>>) -> Option<String> {
    d.map(|d| match &*d.common.title {
        Tag::String(s) => s.clone(),
        t => format!("{t:?}"),
    })
}

#[test]
fn entries_without_data_are_the_games_own_and_broken_ones_are_left_out() {
    let c = context(&[], &[], 0);
    assert_eq!(title(c.by_index(0)), Some("A".into()));
    assert_eq!(
        title(c.by_id("minecraft:server_links")),
        Some("links".into())
    );
    assert!(c.by_id("test:broken").is_none());
    assert!(c.by_index(5).is_none() && c.by_index(99).is_none());
    // A list's dialogs from its tag, in the tag's order.
    let c = context(&[1, 0], &[], 0);
    let set = c.set(&DialogSet::Tag(PAUSE_SCREEN_ADDITIONS.into()));
    assert_eq!(
        set.into_iter()
            .map(|d| title(Some(d)).unwrap())
            .collect::<Vec<_>>(),
        ["B", "A"]
    );
    assert!(c.tag("minecraft:nothing").is_none());
}

#[test]
fn the_game_menus_button_follows_pause_screen_get_custom_additions() {
    // No tag and no links: none. Links only: the server links' dialog.
    assert!(context(&[], &[], 0).pause_addition().is_none());
    assert_eq!(
        title(context(&[], &[], 2).pause_addition()),
        Some("links".into())
    );
    // One addition: it; several: the custom options list, links or not.
    assert_eq!(
        title(context(&[1], &[], 2).pause_addition()),
        Some("B".into())
    );
    assert_eq!(
        title(context(&[0, 1], &[], 0).pause_addition()),
        Some("custom".into())
    );
    // An empty tag counts as none.
    assert_eq!(
        title(context(&[], &[0], 1).pause_addition()),
        Some("links".into())
    );
}

#[test]
fn the_quick_actions_key_follows_get_quick_actions_dialog() {
    assert!(context(&[], &[], 0).quick_actions().is_none());
    assert!(context(&[0], &[], 0).quick_actions().is_none());
    assert_eq!(
        title(context(&[], &[1], 0).quick_actions()),
        Some("B".into())
    );
    assert_eq!(
        title(context(&[], &[0, 1], 0).quick_actions()),
        Some("quick".into())
    );
}

/// A tree of `op` (restricted), `say <message>` and `kill <target>`.
fn tree() -> CommandTree {
    use ruthenium_data::v26_3::registries::CommandArgumentType as T;
    use ruthenium_protocol::commands::ArgumentType;
    let node = |kind, executable, restricted, children: Vec<usize>| CommandNode {
        kind,
        executable,
        restricted,
        children,
        redirect: None,
    };
    let argument = |name: &str, kind| NodeKind::Argument {
        name: name.into(),
        kind,
        suggestions: None,
    };
    CommandTree {
        nodes: vec![
            node(NodeKind::Root, false, false, vec![1, 2, 4]),
            node(NodeKind::Literal("op".into()), true, true, vec![]),
            node(NodeKind::Literal("say".into()), false, false, vec![3]),
            node(
                argument("message", ArgumentType::Plain(T::Message)),
                true,
                false,
                vec![],
            ),
            node(NodeKind::Literal("kill".into()), true, false, vec![5]),
            node(
                argument(
                    "targets",
                    ArgumentType::Entity {
                        single: false,
                        players_only: false,
                    },
                ),
                true,
                false,
                vec![],
            ),
        ],
        root: 0,
    }
}

#[test]
fn a_dialogs_command_is_checked_as_send_unattended_command_checks_it() {
    let t = tree();
    assert_eq!(check_unattended(&t, "kill", 0), CommandCheck::NoIssues);
    assert_eq!(
        check_unattended(&t, "say hi there", 0),
        CommandCheck::SignatureRequired
    );
    // Not a whole command, or not one at all.
    assert_eq!(check_unattended(&t, "say", 0), CommandCheck::ParseErrors);
    assert_eq!(
        check_unattended(&t, "tp 1 2 3", 0),
        CommandCheck::ParseErrors
    );
    assert_eq!(check_unattended(&t, "", 0), CommandCheck::ParseErrors);
    // A restricted command, and a selector the player may use but no one without
    // permissions may: confirmed first.
    assert_eq!(
        check_unattended(&t, "op", 0),
        CommandCheck::PermissionsRequired
    );
    assert_eq!(
        check_unattended(&t, "kill @e", 2),
        CommandCheck::PermissionsRequired
    );
    assert_eq!(
        check_unattended(&t, "kill @e", 0),
        CommandCheck::ParseErrors
    );
    assert_eq!(
        check_unattended(&t, "kill Steve", 0),
        CommandCheck::NoIssues
    );
}

/// The prepared game's items, when the tests are told where the game is.
fn items() -> Option<Arc<Items>> {
    let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
    let version = game.join("versions/26.3");
    let items = Items::load(&version.join("exports"), &version.join("generated/reports"))
        .expect("the prepared game's items");
    Some(Arc::new(items))
}

/// What a session has in play: the items, two enchantments, the logs tag of blocks.
fn in_play(items: Arc<Items>) -> DialogShared {
    let keys = HashMap::from([(
        "minecraft:enchantment".to_owned(),
        vec![
            "minecraft:sharpness".to_owned(),
            "minecraft:unbreaking".to_owned(),
        ],
    )]);
    let tags = [RegistryTags {
        registry: "minecraft:block".to_owned(),
        tags: vec![("minecraft:logs".to_owned(), vec![])],
    }];
    DialogShared {
        items: Some(items),
        registries: Some(Arc::new(TemplateRegistries::new(keys, &tags))),
        tick_rate: 20.0,
        attack_speed: 4.0,
        ..DialogShared::default()
    }
}

fn template(id: &str, count: i32, components: serde_json::Value) -> ItemTemplate {
    let components = match crate::item::json_to_tag(&components) {
        Tag::Compound(c) => Some(Arc::new(c)),
        _ => None,
    };
    ItemTemplate {
        id: id.to_owned(),
        count,
        components,
    }
}

/// A tooltip's lines as their texts and translation keys run together.
fn texts(t: &ItemTooltip) -> Vec<String> {
    fn walk(t: &Tag, out: &mut String) {
        match t {
            Tag::String(s) => out.push_str(s),
            Tag::List(l) => l.iter().for_each(|t| walk(t, out)),
            Tag::Compound(c) => {
                for key in ["text", "translate"] {
                    if let Some(Tag::String(s)) = c.get(key) {
                        out.push_str(s);
                    }
                }
                for key in ["with", "extra"] {
                    if let Some(Tag::List(l)) = c.get(key) {
                        l.iter().for_each(|t| walk(t, out));
                    }
                }
            }
            _ => {}
        }
    }
    t.lines
        .iter()
        .map(|l| {
            let mut s = String::new();
            walk(l, &mut s);
            s
        })
        .collect()
}

fn read(shared: &DialogShared, t: &ItemTemplate) -> (Stack, Option<Arc<ItemTooltip>>) {
    template_tooltip(shared, shared.registries.as_deref(), t)
}

#[test]
fn a_hover_items_components_are_its_stacks() {
    let Some(items) = items() else { return };
    let shared = in_play(items);
    let t = template(
        "minecraft:diamond_sword",
        1,
        json!({
            "minecraft:custom_name": {"text": "Blade", "color": "gold"},
            "minecraft:lore": ["First line", {"text": "Second", "color": "red"}],
            "minecraft:enchantments": {"minecraft:sharpness": 5},
            "unbreakable": {},
            "!minecraft:attribute_modifiers": {},
        }),
    );
    let (stack, tooltip) = read(&shared, &t);
    let tooltip = tooltip.expect("a tooltip");
    let lines = texts(&tooltip);
    assert_eq!(lines[0], "Blade", "{lines:?}");
    assert!(lines.contains(&"First line".to_owned()), "{lines:?}");
    assert!(lines.contains(&"Second".to_owned()), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("item.unbreakable")),
        "{lines:?}"
    );
    // The removed default modifiers leave no attack lines.
    assert!(
        !lines.iter().any(|l| l.contains("attribute.name")),
        "{lines:?}"
    );
    assert_eq!(
        stack.patch.get(Kind::Enchantments),
        Some(&ruthenium_protocol::item::Component::Enchantments(vec![(
            0, 5
        )]))
    );
    assert!(stack.patch.removes(Kind::AttributeModifiers));
}

#[test]
fn a_template_vanilla_would_not_create_is_no_stack() {
    let Some(items) = items() else { return };
    let shared = in_play(items);
    for (what, t) in [
        (
            "over the maximum",
            template("minecraft:diamond_sword", 2, json!({})),
        ),
        (
            "damageable and stackable",
            template("minecraft:stick", 1, json!({"max_damage": 5})),
        ),
        (
            "holding too many",
            template(
                "minecraft:bundle",
                1,
                json!({"bundle_contents": [{"id": "minecraft:diamond_sword", "count": 2}]}),
            ),
        ),
        (
            "refused by the codec",
            template("minecraft:stick", 1, json!({"damage": -1})),
        ),
        (
            "an unknown component",
            template("minecraft:stick", 1, json!({"minecraft:nope": 1})),
        ),
        ("an unknown item", template("minecraft:nope", 1, json!({}))),
    ] {
        let (stack, tooltip) = read(&shared, &t);
        assert!(stack.is_empty(), "{what}");
        assert!(tooltip.is_none(), "{what}");
    }
    // Within its own maximum it is made.
    let (stack, _) = read(
        &shared,
        &template("minecraft:stick", 32, json!({"max_stack_size": 32})),
    );
    assert_eq!(stack.count, 32);
}

#[test]
fn a_container_items_tooltip_has_its_contents() {
    let Some(items) = items() else { return };
    let shared = in_play(items);
    let t = template(
        "minecraft:shulker_box",
        1,
        json!({"container": [{"slot": 0, "item": {"id": "minecraft:diamond", "count": 3}}]}),
    );
    let (_, tooltip) = read(&shared, &t);
    assert!(tooltip.expect("a tooltip").contents.is_some());
    let t = template(
        "minecraft:bundle",
        1,
        json!({"bundle_contents": [{"id": "minecraft:diamond", "count": 3}]}),
    );
    let (_, tooltip) = read(&shared, &t);
    assert!(tooltip.expect("a tooltip").bundle.is_some());
}

#[test]
fn in_configuration_registry_keys_and_tags_are_not_read() {
    let Some(items) = items() else { return };
    let mut shared = in_play(items.clone());
    let named = template("minecraft:stick", 1, json!({"custom_name": "Named"}));
    let enchanted = template(
        "minecraft:stick",
        1,
        json!({"enchantments": {"minecraft:sharpness": 1}}),
    );
    let dialog = |shared: &DialogShared, t: &ItemTemplate| {
        template_tooltip(shared, shared.dialog_registries(), t).0
    };
    assert!(!dialog(&shared, &enchanted).is_empty());
    shared.configuring = true;
    assert!(dialog(&shared, &enchanted).is_empty());
    assert!(!dialog(&shared, &named).is_empty());
    // Before the first play there are no registries at all, but the items.
    let first = DialogShared {
        items: Some(items),
        ..DialogShared::default()
    };
    assert!(dialog(&first, &enchanted).is_empty());
    assert_eq!(
        texts(&template_tooltip(&first, None, &named).1.unwrap())[0],
        "Named"
    );
}

#[test]
fn tags_follow_the_servers_updates() {
    let Some(items) = items() else { return };
    let mut shared = in_play(items);
    let t = template(
        "minecraft:stick",
        1,
        json!({"can_break": {"blocks": "#minecraft:planks"}}),
    );
    assert!(read(&shared, &t).0.is_empty());
    let update = [RegistryTags {
        registry: "minecraft:block".to_owned(),
        tags: vec![("minecraft:planks".to_owned(), vec![])],
    }];
    Arc::make_mut(shared.registries.as_mut().unwrap()).set_tags(&update);
    assert!(!read(&shared, &t).0.is_empty());
}

#[test]
fn the_dev_flag_leaves_the_components_unread() {
    let Some(items) = items() else { return };
    let mut shared = in_play(items);
    shared.ignore_components = true;
    let t = template(
        "minecraft:stick",
        1,
        json!({"custom_name": "Named", "damage": -1}),
    );
    let (stack, tooltip) = read(&shared, &t);
    assert!(stack.patch.is_empty());
    assert_ne!(texts(&tooltip.unwrap())[0], "Named");
}
