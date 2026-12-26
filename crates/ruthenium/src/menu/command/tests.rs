use std::sync::Arc;

use ruthenium_protocol::nbt::Tag;

use super::*;
use crate::account::Accounts;
use crate::settings::SettingsFile;

fn opened(entity: i32) -> Menu {
    let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
    m.layout((1600, 900));
    m.screen = Screen::Game;
    open(&mut m, entity);
    m
}

fn open(m: &mut Menu, entity: i32) {
    let cart = CommandCart {
        command: "say hi".into(),
        last_output: None,
        track_output: true,
    };
    m.command_open(entity, cart);
}

#[test]
fn it_opens_over_the_world_and_closes_to_it() {
    let mut m = opened(5);
    assert!(m.command_showing() && m.wants_text_input());
    m.command_outcome(CommandOutcome::Click);
    assert!(m.command_showing() && m.clicks == 1);
    m.command_outcome(CommandOutcome::Copy("say hi".into()));
    assert_eq!(m.book_take_clipboard().as_deref(), Some("say hi"));
    m.command_outcome(CommandOutcome::Close);
    assert!(matches!(m.screen, Screen::Game) && m.commands.screen.is_none());
    open(&mut m, 5);
    m.command_outcome(CommandOutcome::Done {
        command: "say no".into(),
        track_output: false,
    });
    assert!(matches!(m.screen, Screen::Game) && m.commands.screen.is_none());
}

/// Its minecart gone, or the server closing the screen; a portal leaves it
/// (`isPauseScreen`).
#[test]
fn it_goes_with_its_minecart() {
    let mut m = opened(5);
    m.command_gone(6);
    m.command_output(6, Some(Arc::new(Tag::String("no".into()))));
    m.closing_portal();
    assert!(m.command_showing());
    m.command_gone(5);
    assert!(matches!(m.screen, Screen::Game) && m.commands.screen.is_none());
    open(&mut m, 5);
    m.closing_server_closed();
    assert!(matches!(m.screen, Screen::Game) && m.commands.screen.is_none());
}
