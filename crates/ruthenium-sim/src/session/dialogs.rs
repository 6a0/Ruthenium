//! Dialogs on the game thread's side (`ClientCommonPacketListenerImpl`'s
//! `handleShowDialog`, `handleClearDialog`, `handleServerLinks` and its
//! `DialogConnectionAccess`): the `minecraft:dialog` registry and its tags from the
//! configuration (entries named without data are the player's game's own), the
//! server's links, a dialog's item bodies made into stacks with their tooltips, the
//! command check a dialog's command goes through, and the custom click actions sent
//! back.

use std::sync::{Arc, Mutex};

use ruthenium_protocol::commands::CommandTree;
use ruthenium_protocol::dialog::{
    self, Body, Dialog, DialogRef, DialogSet, ItemTemplate, ServerLink, Shown,
};
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::{RegistryEntry, RegistryTags};
use ruthenium_protocol::packets::{configuration as cfg, play};

use super::{Game, Phase, Session, SessionEvent, lock};
use crate::environment::LocalRegistries;
use crate::item::{Items, Stack};
use crate::session::ItemTooltip;

pub const DIALOG: &str = "minecraft:dialog";
/// `DialogTags.PAUSE_SCREEN_ADDITIONS`, `DialogTags.QUICK_ACTIONS`.
pub const PAUSE_SCREEN_ADDITIONS: &str = "minecraft:pause_screen_additions";
pub const QUICK_ACTIONS: &str = "minecraft:quick_actions";

/// The registry's entries, its tags and the server's links: what the client's own
/// dialogs (the pause menu's, the quick actions, the links) and a dialog's references
/// are looked up in.
#[derive(Debug, Clone, Default)]
pub struct DialogContext {
    /// By network id: the id and the dialog (none if it could not be read).
    entries: Vec<(String, Option<Arc<Dialog>>)>,
    /// The tags: their members' network ids.
    tags: Vec<(String, Vec<i32>)>,
    /// The server's links (`ServerLinks`), the valid ones.
    pub links: Vec<ServerLink>,
}

impl DialogContext {
    /// From the configuration's registries and tags.
    pub fn resolve(
        registries: &[(String, Vec<RegistryEntry>)],
        tags: &[RegistryTags],
        local: &LocalRegistries,
        links: Vec<ServerLink>,
    ) -> DialogContext {
        let entries = registries
            .iter()
            .find(|(r, _)| r == DIALOG)
            .map_or(&[][..], |(_, e)| e.as_slice())
            .iter()
            .map(|e| {
                let def = match &e.data {
                    Some(t) => Some(t.clone()),
                    None => local
                        .get(DIALOG)
                        .and_then(|l| l.get(&e.id))
                        .map(crate::item::json_to_tag),
                };
                let dialog = def.and_then(|t| match Dialog::from_tag(&t) {
                    Ok(d) => Some(Arc::new(d)),
                    Err(err) => {
                        eprintln!("[dialog] the registry's {} can't be read: {err}", e.id);
                        None
                    }
                });
                (e.id.clone(), dialog)
            })
            .collect();
        let mut c = DialogContext {
            entries,
            tags: Vec::new(),
            links,
        };
        c.set_tags(tags);
        c
    }

    /// The registry's tags, as the server sent them (`update_tags` replaces them).
    pub fn set_tags(&mut self, tags: &[RegistryTags]) {
        if let Some(t) = tags.iter().find(|t| t.registry == DIALOG) {
            self.tags = t.tags.clone();
        }
    }

    pub fn by_index(&self, i: u32) -> Option<Arc<Dialog>> {
        self.entries.get(i as usize)?.1.clone()
    }

    pub fn by_id(&self, id: &str) -> Option<Arc<Dialog>> {
        self.entries.iter().find(|(n, _)| n == id)?.1.clone()
    }

    pub fn resolve_ref(&self, r: &DialogRef) -> Option<Arc<Dialog>> {
        match r {
            DialogRef::Id(id) => self.by_id(id),
            DialogRef::Inline(d) => Some(d.clone()),
        }
    }

    /// A tag's dialogs, in its order (`None`: no such tag).
    pub fn tag(&self, name: &str) -> Option<Vec<Arc<Dialog>>> {
        let (_, ids) = self.tags.iter().find(|(n, _)| n == name)?;
        Some(
            ids.iter()
                .filter_map(|&i| self.by_index(i as u32))
                .collect(),
        )
    }

    /// A holder set's dialogs.
    pub fn set(&self, s: &DialogSet) -> Vec<Arc<Dialog>> {
        match s {
            DialogSet::Tag(t) => self.tag(t).unwrap_or_default(),
            DialogSet::List(l) => l.iter().filter_map(|r| self.resolve_ref(r)).collect(),
        }
    }

    /// `PauseScreen.getCustomAdditions`: the one dialog of the tag, the custom options
    /// list for several, else the server links' dialog when there are links.
    pub fn pause_addition(&self) -> Option<Arc<Dialog>> {
        if let Some(additions) = self.tag(PAUSE_SCREEN_ADDITIONS).filter(|t| !t.is_empty()) {
            return if additions.len() == 1 {
                additions.into_iter().next()
            } else {
                self.by_id("minecraft:custom_options")
            };
        }
        if self.links.is_empty() {
            None
        } else {
            self.by_id("minecraft:server_links")
        }
    }

    /// `Minecraft.getQuickActionsDialog`: the one dialog of the tag, else the quick
    /// actions list.
    pub fn quick_actions(&self) -> Option<Arc<Dialog>> {
        let actions = self.tag(QUICK_ACTIONS)?;
        match actions.len() {
            0 => None,
            1 => actions.into_iter().next(),
            _ => self.by_id("minecraft:quick_actions"),
        }
    }
}

/// What the main thread reads of the game thread for dialogs.
#[derive(Debug, Clone, Default)]
pub(super) struct DialogShared {
    pub context: Arc<DialogContext>,
    pub items: Option<Arc<Items>>,
    pub commands: Arc<CommandTree>,
    pub permission_level: i32,
    pub tick_rate: f32,
    pub attack_speed: f64,
    pub advanced: bool,
}

pub(super) type SharedDialogs = Arc<Mutex<DialogShared>>;

impl Session {
    /// The dialog registry, its tags and the server's links, as of now.
    pub fn dialog_context(&self) -> Arc<DialogContext> {
        lock(&self.dialogs).context.clone()
    }

    /// A dialog's item bodies as stacks (`ItemStackTemplate.create`), in the body's
    /// order, with their tooltips. The components the template names are not read: the
    /// stack is the item's own.
    pub fn dialog_items(&self, d: &Dialog) -> Vec<(Stack, Option<Arc<ItemTooltip>>)> {
        let shared = lock(&self.dialogs).clone();
        let registry = ruthenium_data::v26_3::registries::REGISTRIES
            .iter()
            .find(|r| r.name == "minecraft:item");
        d.common
            .body
            .iter()
            .filter_map(|b| match b {
                Body::Item { item, .. } => Some(item),
                _ => None,
            })
            .map(|t| template_tooltip(&shared, registry, t))
            .collect()
    }

    /// A `show_item` hover event's tooltip (`setTooltipForNextFrame` of
    /// `ItemStackTemplate.create`): the item's own stack, as for a dialog's item.
    pub fn chat_click_item_tooltip(&self, t: &ItemTemplate) -> Option<Arc<ItemTooltip>> {
        let shared = lock(&self.dialogs).clone();
        let registry = ruthenium_data::v26_3::registries::REGISTRIES
            .iter()
            .find(|r| r.name == "minecraft:item");
        template_tooltip(&shared, registry, t).1
    }

    /// `verifyCommand` for a command (its slash taken off) a dialog runs.
    pub fn dialog_check_command(&self, command: &str) -> crate::command::CommandCheck {
        let s = lock(&self.dialogs);
        crate::command::check_unattended(&s.commands, command, s.permission_level)
    }

    /// Sends a command as it is (`ServerboundChatCommandPacket`, unsigned), in play.
    pub fn dialog_send_command(&self, command: &str) {
        self.handoff
            .push_control(super::Command::DialogRun(command.to_owned()));
    }

    /// `ServerboundCustomClickActionPacket`.
    pub fn dialog_custom_action(&self, id: &str, payload: Option<Tag>) {
        self.handoff
            .push_control(super::Command::DialogCustom(id.to_owned(), payload));
    }
}

impl Game {
    /// `handleShowDialog`: the dialog, looked up if the server named it.
    pub(super) fn dialog_show(&mut self, shown: Shown) {
        let dialog = match shown {
            Shown::Inline(d) => Some(d),
            Shown::Registry(i) => {
                let d = lock(&self.dialogs).context.by_index(i);
                if d.is_none() {
                    eprintln!("[dialog] the server named a dialog the registry doesn't have: {i}");
                }
                d
            }
            Shown::Unreadable(why) => {
                eprintln!("[dialog] the server sent a dialog that can't be read: {why}");
                None
            }
        };
        if let Some(d) = dialog {
            self.report(SessionEvent::ShowDialog(d));
        }
    }

    /// `handleServerLinks`.
    pub(super) fn dialog_links(&mut self, links: Vec<ServerLink>) {
        let links = dialog::trusted_links(links);
        let mut s = lock(&self.dialogs);
        Arc::make_mut(&mut s.context).links = links;
    }

    /// The configuration ended: its dialog registry and tags.
    pub(super) fn dialog_configure(&mut self) {
        let none = LocalRegistries::new();
        let local = self.physics.as_ref().map_or(&none, |p| &*p.registries);
        let mut s = lock(&self.dialogs);
        let links = std::mem::take(&mut Arc::make_mut(&mut s.context).links);
        s.context = Arc::new(DialogContext::resolve(
            &self.configured.registries,
            &self.configured.tags,
            local,
            links,
        ));
        s.items = self.physics.as_ref().map(|p| p.items.clone());
    }

    /// The server's tags changed in play.
    pub(super) fn dialog_tags(&mut self, tags: &[RegistryTags]) {
        let mut s = lock(&self.dialogs);
        Arc::make_mut(&mut s.context).set_tags(tags);
    }

    /// What a dialog's commands are checked with, and its tooltips read, as of this frame.
    pub(super) fn dialog_frame(&mut self) {
        let Some(w) = &self.world else {
            return;
        };
        let mut s = lock(&self.dialogs);
        s.permission_level = w.player.permission_level;
        s.tick_rate = w.tick_rate_manager.tick_rate();
        s.attack_speed = w.player.attributes.attack_speed.base;
        s.advanced = self.tooltips_advanced();
    }

    /// The server's command graph changed: dialogs' commands are checked against it.
    pub(super) fn dialog_set_commands(&mut self) {
        lock(&self.dialogs).commands = Arc::new(self.commands.clone());
    }

    /// Sends a custom click action in the phase the session is in.
    pub(super) fn dialog_custom(&mut self, id: &str, payload: Option<&Tag>) {
        let packet = match self.phase {
            Phase::Configuration => cfg::custom_click_action(id, payload),
            Phase::Play => play::custom_click_action(id, payload),
            Phase::Login => return,
        };
        match packet {
            Some(p) => self.connection.send(p),
            None => eprintln!("[dialog] a custom action's payload is too large to send: {id}"),
        }
    }

    /// A dialog's command, unsigned (`ServerboundChatCommandPacket`), in play.
    pub(super) fn dialog_command(&mut self, command: &str) {
        if self.phase == Phase::Play && self.world.is_some() {
            self.connection.send(play::chat_command(command));
        }
    }
}

#[cfg(test)]
mod tests;

/// A template's stack (its components not read) and its tooltip, if it has lines.
fn template_tooltip(
    shared: &DialogShared,
    registry: Option<&ruthenium_data::registry::Registry>,
    t: &ItemTemplate,
) -> (Stack, Option<Arc<ItemTooltip>>) {
    let (Some(items), Some(id)) = (&shared.items, registry.and_then(|r| r.id_of(&t.id))) else {
        return (Stack::empty(), None);
    };
    let stack = items.new_stack(id as i32, t.count);
    let cx = crate::tooltip::Context {
        items,
        advanced: shared.advanced,
        creative: false,
        player: Some((1.0, shared.attack_speed)),
        tick_rate: shared.tick_rate,
    };
    let lines = crate::tooltip::lines(&stack, &cx);
    let tooltip = (!lines.is_empty()).then(|| {
        Arc::new(ItemTooltip {
            slot: 0,
            lines: lines.into_iter().map(Arc::new).collect(),
            style: crate::tooltip::style(&stack),
            // (A template's item has no components to hold anything.)
            contents: None,
            bundle: None,
        })
    });
    (stack, tooltip)
}
