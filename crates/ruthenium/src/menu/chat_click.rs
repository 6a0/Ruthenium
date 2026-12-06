//! Clicks and the pointer on the chat screen (`ChatScreen.mouseClicked`,
//! `handleComponentClicked`, `extractRenderState`'s hover): the chat's text takes a click
//! after the command suggestions (its click event run as a dialog's action runs one,
//! [`super::dialog`]; with Shift its insertion put in the edit box), then the edit box
//! (the caret, Shift's selection, a double click's word, dragging); the text under the
//! pointer shows its hover event, a message tag's area its text.

use std::sync::Arc;
use std::time::Instant;

use ruthenium_protocol::dialog::ClickEvent;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::HoverEvent;
use ruthenium_protocol::text::active::uuid_string;
use ruthenium_ui::hud::{ChatHover, ChatTooltip};

use super::{Menu, Screen};

/// `ChatComponent.QUEUE_EXPAND_ID` and `GO_TO_RESTRICTIONS_SCREEN`: the chat's own links
/// (to the messages held back by Chat Delay, and to the chat restrictions).
const QUEUE_EXPAND: &str = "minecraft:internal/expand_chat_queue";
const RESTRICTIONS: &str = "minecraft:internal/go_to_restrictions_screen";

impl Menu {
    /// A press of the left button on the chat screen at `(x, y)` (GUI units), after the
    /// suggestions' list passed it on: the chat's text, then the edit box. Whether the
    /// screen took it (for a double click after).
    pub(super) fn chat_click(&mut self, (x, y): (f64, f64), shift: bool, now: Instant) -> bool {
        let pointer = (x as i32, y as i32);
        if self.chat_click_text(pointer, shift) {
            self.chat_click_taken(now);
            return true;
        }
        let Screen::Chat(chat) = &mut self.screen else {
            return false;
        };
        let double = chat.chat_click_double(now);
        if chat.chat_click_edit((x, y), shift, double) {
            chat.chat_click_taken(now);
            return true;
        }
        false
    }

    /// The screen (if it is still the chat) took a click now.
    pub(super) fn chat_click_taken(&mut self, now: Instant) {
        if let Screen::Chat(chat) = &mut self.screen {
            chat.chat_click_taken(now);
        }
    }

    /// `handleComponentClicked`: with Shift, the text's insertion goes in the edit box and
    /// the click goes on; else its click event runs. Whether it took the click.
    fn chat_click_text(&mut self, pointer: (i32, i32), shift: bool) -> bool {
        let Screen::Chat(chat) = &self.screen else {
            return false;
        };
        let Some(active) = chat.chat_click_find(pointer, shift) else {
            return false;
        };
        if shift {
            if let Some(insertion) = &active.insertion {
                self.chat_suggest(|chat, ctx, _| chat.chat_click_insert(insertion, ctx));
            }
            return false;
        }
        let Some(event) = active.click else {
            return false;
        };
        match &event {
            // (No message is held back here, so there is nothing to show more of; and the
            // chat restrictions have no screen yet.)
            ClickEvent::Custom { id, .. } if id == QUEUE_EXPAND => {}
            ClickEvent::Custom { id, .. } if id == RESTRICTIONS => {
                eprintln!("[chat] the chat restrictions screen is not there yet");
            }
            _ => self.chat_click_run(event),
        }
        true
    }

    /// The pointer moved with the left button held: the edit box's selection follows.
    pub(super) fn chat_click_dragged(&mut self) {
        let x = self.gui_pointer().map(|p| p.x);
        if let (Screen::Chat(chat), Some(x)) = (&mut self.screen, x) {
            chat.chat_click_drag(x);
        }
    }

    /// The frame's part: what the pointer is over in the chat, as a tooltip for the HUD
    /// (`componentHoverEffect`; a message tag's text first).
    pub(super) fn chat_click_frame(&mut self) {
        let pointer = self
            .gui_pointer()
            .filter(|_| self.mouse.is_some())
            .map(|p| (p.x.floor() as i32, p.y.floor() as i32));
        let advanced = self.settings.settings.advanced_tooltips;
        let off = self.chat_hover_off;
        let Screen::Chat(chat) = &mut self.screen else {
            return;
        };
        if off {
            chat.chat_click_tooltip(None, None);
            return;
        }
        let tooltip = match pointer.and_then(|p| chat.chat_click_hover(p)) {
            None => None,
            Some(ChatHover::Tip(text)) => Some(ChatTooltip::Tag(text.clone())),
            Some(ChatHover::Text(active)) => match &active.hover {
                Some(HoverEvent::ShowText(text)) => Some(ChatTooltip::Text(text.clone())),
                Some(HoverEvent::ShowItem(item)) => self
                    .session
                    .as_ref()
                    .and_then(|s| s.chat_click_item_tooltip(item))
                    .map(ChatTooltip::Item),
                // (Only with advanced tooltips, F3 + H.)
                Some(HoverEvent::ShowEntity { id, uuid, name }) if advanced => {
                    Some(ChatTooltip::Lines(entity_lines(id, *uuid, name.as_ref())))
                }
                _ => None,
            },
        };
        chat.chat_click_tooltip(pointer, tooltip);
    }
}

/// `EntityTooltipInfo.getTooltipLines`: the name if it has one, "Type: " and the type's
/// name, the UUID.
fn entity_lines(id: &str, uuid: u128, name: Option<&Arc<Tag>>) -> Vec<Arc<Tag>> {
    let mut lines: Vec<Arc<Tag>> = name.cloned().into_iter().collect();
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let mut kind = Compound::new();
    kind.put(
        "translate",
        Tag::String(format!("entity.{namespace}.{}", path.replace('/', "."))),
    );
    let mut line = Compound::new();
    line.put("translate", Tag::String("gui.entity_tooltip.type".into()));
    line.put("with", Tag::List(vec![Tag::Compound(kind)]));
    lines.push(Arc::new(Tag::Compound(line)));
    lines.push(Arc::new(Tag::String(uuid_string(uuid))));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entitys_lines_are_its_name_type_and_uuid() {
        let lines = entity_lines(
            "minecraft:pig",
            1 << 64 | 2,
            Some(&Arc::new(Tag::String("Bob".into()))),
        );
        let plain: Vec<String> = lines
            .iter()
            .map(|l| ruthenium_protocol::text::StyledText::from_nbt_in(l, &()).plain())
            .collect();
        assert_eq!(
            plain,
            [
                "Bob",
                "gui.entity_tooltip.type",
                "00000000-0000-0001-0000-000000000002"
            ]
        );
        let Tag::Compound(c) = &*lines[1] else {
            panic!()
        };
        let Some(Tag::List(with)) = c.get("with") else {
            panic!()
        };
        let Tag::Compound(kind) = &with[0] else {
            panic!()
        };
        assert_eq!(
            kind.get("translate"),
            Some(&Tag::String("entity.minecraft.pig".into()))
        );
        assert_eq!(entity_lines("cow", 0, None).len(), 2);
        // `Util.makeDescriptionId`: a path's slashes as dots.
        let lines = entity_lines("custom:a/b", 0, None);
        let Tag::Compound(c) = &*lines[0] else {
            panic!()
        };
        let Some(Tag::List(with)) = c.get("with") else {
            panic!()
        };
        let Tag::Compound(kind) = &with[0] else {
            panic!()
        };
        assert_eq!(
            kind.get("translate"),
            Some(&Tag::String("entity.custom.a.b".into()))
        );
    }
}
