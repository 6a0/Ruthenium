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
