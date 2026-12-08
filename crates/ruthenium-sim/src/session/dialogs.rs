//! Dialogs on the game thread's side (`ClientCommonPacketListenerImpl`'s
//! `handleShowDialog`, `handleClearDialog`, `handleServerLinks` and its
//! `DialogConnectionAccess`): the `minecraft:dialog` registry and its tags from the
//! configuration (entries named without data are the player's game's own), the
//! server's links, a dialog's item bodies and `show_item` hover events made into stacks
//! with their tooltips, the command check a dialog's command goes through, and the
//! custom click actions sent back.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::commands::CommandTree;
use ruthenium_protocol::dialog::{
    self, Body, Dialog, DialogRef, DialogSet, ItemTemplate, ServerLink, Shown,
};
use ruthenium_protocol::item::codec;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::{RegistryEntry, RegistryTags};
use ruthenium_protocol::packets::{configuration as cfg, play};
use ruthenium_protocol::wire::full_identifier;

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

/// The registries an item template's components are read with in play (vanilla's
/// `RegistryOps`): the keys of the registries the configuration sent, by id, and the
/// tags the server sent.
#[derive(Debug, Clone, Default)]
pub(super) struct TemplateRegistries {
    keys: HashMap<String, Vec<String>>,
    tags: HashMap<String, HashSet<String>>,
}

impl TemplateRegistries {
    fn new(keys: HashMap<String, Vec<String>>, tags: &[RegistryTags]) -> TemplateRegistries {
        let mut r = TemplateRegistries {
            keys,
            tags: HashMap::new(),
        };
        r.set_tags(tags);
        r
    }

    /// The tags of the registries `tags` names (`update_tags` replaces a registry's).
    fn set_tags(&mut self, tags: &[RegistryTags]) {
        for t in tags {
            let names = t.tags.iter().map(|(n, _)| full_identifier(n)).collect();
            self.tags.insert(full_identifier(&t.registry), names);
        }
    }
}

impl codec::Registries for TemplateRegistries {
    fn id(&self, registry: &str, key: &str) -> Option<i32> {
        let keys = self.keys.get(registry)?;
        keys.iter().position(|k| k == key).map(|i| i as i32)
    }

    fn has_tag(&self, registry: &str, tag: &str) -> bool {
        self.tags.get(registry).is_some_and(|t| t.contains(tag))
    }
}

/// What the main thread reads of the game thread for dialogs.
#[derive(Debug, Clone, Default)]
pub(super) struct DialogShared {
    pub context: Arc<DialogContext>,
    /// The items: there from the start, so that a dialog shown in configuration has
    /// its stacks.
    pub items: Option<Arc<Items>>,
    /// The registries of the last play phase (none before the first).
    pub registries: Option<Arc<TemplateRegistries>>,
    /// In a configuration after play: a dialog shown now is read without registries
    /// (`Dialog.CONTEXT_FREE_STREAM_CODEC`), as one before the first play.
    pub configuring: bool,
    /// The `--item-components off` dev flag: templates are their items' own stacks.
    pub ignore_components: bool,
    pub commands: Arc<CommandTree>,
    pub permission_level: i32,
    pub tick_rate: f32,
    pub attack_speed: f64,
    pub advanced: bool,
}

pub(super) type SharedDialogs = Arc<Mutex<DialogShared>>;

impl DialogShared {
    /// The registries a dialog's components are read with: none in configuration
    /// (`Dialog.CONTEXT_FREE_STREAM_CODEC`, `ItemStackTemplate.CODEC` without
    /// `RegistryOps`), the play phase's in play.
    fn dialog_registries(&self) -> Option<&TemplateRegistries> {
        self.registries.as_deref().filter(|_| !self.configuring)
    }
}

/// A session's dialog state at its start: the items it has from the start.
pub(super) fn new_shared(physics: Option<&super::Physics>) -> SharedDialogs {
    Arc::new(Mutex::new(DialogShared {
        items: physics.map(|p| p.items.clone()),
        ..DialogShared::default()
    }))
}

impl Session {
    /// The dialog registry, its tags and the server's links, as of now.
    pub fn dialog_context(&self) -> Arc<DialogContext> {
        lock(&self.dialogs).context.clone()
    }

    /// A dialog's item bodies as stacks (`ItemStackTemplate.create`), in the body's
    /// order, with their tooltips. In configuration the components are read without
    /// registries, as vanilla reads a dialog there.
    pub fn dialog_items(&self, d: &Dialog) -> Vec<(Stack, Option<Arc<ItemTooltip>>)> {
        let shared = lock(&self.dialogs).clone();
        let registries = shared.dialog_registries();
        d.common
            .body
            .iter()
            .filter_map(|b| match b {
                Body::Item { item, .. } => Some(item),
                _ => None,
            })
            .map(|t| template_tooltip(&shared, registries, t))
            .collect()
    }

    /// A `show_item` hover event's tooltip (`GuiGraphicsExtractor.componentHoverEffect`:
    /// `setTooltipForNextFrame` of `ItemStackTemplate.create`). Chat arrives in play, so
    /// its components are read with the play registries.
    pub fn chat_click_item_tooltip(&self, t: &ItemTemplate) -> Option<Arc<ItemTooltip>> {
        let shared = lock(&self.dialogs).clone();
        template_tooltip(&shared, shared.registries.as_deref(), t).1
    }

    /// The `--item-components` dev flag: off, a hover's or a dialog's item is its item's
    /// own stack, its components not read.
    pub fn set_item_components(&self, on: bool) {
        lock(&self.dialogs).ignore_components = !on;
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
        s.registries = Some(Arc::new(TemplateRegistries::new(
            self.configured.keys(),
            &self.configured.tags,
        )));
        s.configuring = false;
    }

    /// Play went back to configuration: dialogs are read without registries until it ends.
    pub(super) fn dialog_reconfigure(&mut self) {
        lock(&self.dialogs).configuring = true;
    }

    /// The server's tags changed in play.
    pub(super) fn dialog_tags(&mut self, tags: &[RegistryTags]) {
        let mut s = lock(&self.dialogs);
        Arc::make_mut(&mut s.context).set_tags(tags);
        if let Some(r) = &mut s.registries {
            Arc::make_mut(r).set_tags(tags);
        }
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

/// A template's stack (`ItemStackTemplate.create`) and its tooltip, if it has lines,
/// with its contents' and a bundle's pictures as a slot's tooltip has them. Its components
/// are read by their codecs, with `registries` (none: as in configuration). A template
/// whose components vanilla's codec refuses makes no stack here: vanilla refuses the
/// whole text component or dialog around it (and, sent in a packet, the packet), which
/// is kept and shown without it.
fn template_tooltip(
    shared: &DialogShared,
    registries: Option<&TemplateRegistries>,
    t: &ItemTemplate,
) -> (Stack, Option<Arc<ItemTooltip>>) {
    let Some(items) = &shared.items else {
        return (Stack::empty(), None);
    };
    let components = t
        .components
        .as_deref()
        .filter(|_| !shared.ignore_components);
    let registries = registries.map(|r| r as &dyn codec::Registries);
    let Some(stack) = codec::template(&t.id, t.count, components, registries)
        .ok()
        .map(|s| items.stack(&s))
        .filter(|s| valid_strict(s, items))
    else {
        return (Stack::empty(), None);
    };
    let cx = crate::tooltip::Context {
        items,
        advanced: shared.advanced,
        creative: false,
        player: Some((1.0, shared.attack_speed)),
        tick_rate: shared.tick_rate,
    };
    let (lines, contents) = crate::tooltip::lines_and_contents(&stack, &cx);
    let tooltip = (!lines.is_empty()).then(|| {
        Arc::new(ItemTooltip {
            slot: 0,
            lines: lines.into_iter().map(Arc::new).collect(),
            style: crate::tooltip::style(&stack),
            contents: contents.map(Arc::new),
            bundle: crate::tooltip::bundle::bundle(&stack, items, -1).map(Arc::new),
        })
    });
    (stack, tooltip)
}

/// `ItemStack.validateStrict` (what `ItemStackTemplate.create` keeps): not both damageable
/// and stackable, the stacks it holds (a container's, a bundle's, a crossbow's) and the
/// stack itself no larger than their maximum.
fn valid_strict(stack: &Stack, items: &Items) -> bool {
    use ruthenium_protocol::item::Component;
    if stack.c.max_damage.is_some() && stack.max_stack_size() > 1 {
        return false;
    }
    let held = [
        Kind::Container,
        Kind::BundleContents,
        Kind::ChargedProjectiles,
    ];
    for kind in held {
        let contained = match stack.patch.get(kind) {
            Some(
                Component::Container(l)
                | Component::BundleContents(l)
                | Component::ChargedProjectiles(l),
            ) => l,
            _ => continue,
        };
        let too_many = contained
            .iter()
            .filter(|s| !s.is_empty())
            .any(|s| s.count > items.stack(s).max_stack_size());
        if too_many {
            return false;
        }
    }
    stack.count <= stack.max_stack_size()
}
