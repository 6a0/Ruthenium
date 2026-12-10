//! The advancements' side of the session (`ClientPacketListener.handleUpdateAdvancementsPacket`,
//! `handleSelectAdvancementsTab`): the client's tree, published for the advancements
//! screen, the toasts a packet earns, and `ServerboundSeenAdvancementsPacket` as the
//! screen asks.

use std::sync::{Arc, Mutex};

use ruthenium_protocol::advancement::{SeenAdvancements, UpdateAdvancements};
use ruthenium_protocol::packets::play;

use super::{Game, Phase, SessionEvent};
use crate::advancements::AdvancementsView;
use crate::item::{Items, Stack};
use crate::recipe_book::Resolve;

/// What the game thread last published of the advancements.
#[derive(Debug, Clone, Default)]
pub(super) struct SharedAdvancements(Arc<Mutex<Arc<AdvancementsView>>>);

impl SharedAdvancements {
    pub(super) fn get(&self) -> Arc<AdvancementsView> {
        super::lock(&self.0).clone()
    }

    fn set(&self, view: AdvancementsView) {
        *super::lock(&self.0) = Arc::new(view);
    }
}

static NO_ITEMS: std::sync::LazyLock<Items> = std::sync::LazyLock::new(Items::default);

impl Game {
    fn advancement_items(&self) -> &Items {
        self.physics.as_ref().map_or(&NO_ITEMS, |p| &p.items)
    }

    /// A new connection's advancements (`new ClientAdvancements` with the listener).
    pub(super) fn advancements_reset(&mut self) {
        self.advancements.reset();
        self.advancements_shared.set(self.advancements.view());
    }

    /// `handleUpdateAdvancementsPacket`: the tree and progress updated, published, and
    /// a toast for each advancement it finished (`addToast(new AdvancementToast)`).
    pub(super) fn advancements_update(&mut self, packet: UpdateAdvancements) {
        let (added, removed, progress, reset) = (
            packet.added.len(),
            packet.removed.len(),
            packet.progress.len(),
            packet.reset,
        );
        let items: &Items = self.physics.as_ref().map_or(&NO_ITEMS, |p| &p.items);
        let toasts = self
            .advancements
            .update(packet, |s: &ruthenium_protocol::item::ItemStack| {
                items.stack(s)
            });
        if crate::menu::log_enabled() {
            eprintln!(
                "[advancements] got update_advancements: reset {reset}, {added} added, {removed} removed, {progress} progressed; {} known, {} toasts",
                self.advancements.len(),
                toasts.len()
            );
        }
        self.advancements_shared.set(self.advancements.view());
        for t in toasts {
            self.report(SessionEvent::AdvancementToast(t));
        }
    }

    /// `handleSelectAdvancementsTab`: the tab the server names, if the tree has it
    /// (`setSelectedTab(get(id), false)`).
    pub(super) fn advancements_select(&mut self, tab: Option<String>) {
        let tab = tab.and_then(|id| self.advancements.get(&id).map(|n| n.id.clone()));
        if crate::menu::log_enabled() {
            eprintln!("[advancements] got select_advancements_tab: {tab:?}");
        }
        self.report(SessionEvent::AdvancementsSelectTab(tab));
    }

    /// `ServerboundSeenAdvancementsPacket`, while in play.
    pub(super) fn advancements_seen(&mut self, action: SeenAdvancements) {
        if self.phase != Phase::Play {
            return;
        }
        if crate::menu::log_enabled() {
            eprintln!("[advancements] sends seen_advancements {action:?}");
        }
        self.connection.send(play::seen_advancements(&action));
    }

    /// `RecipeToast.addOrUpdate` for a recipe the server notified of: the first stack
    /// of its station and of its result (`resolveForFirstStack`).
    pub(super) fn advancements_recipe_toast(
        &self,
        display: &ruthenium_protocol::recipe::RecipeDisplay,
    ) {
        let resolve = Resolve {
            items: self.advancement_items(),
            item_tags: self.containers.work.item_tags(),
        };
        let first = |d| {
            resolve
                .stacks(d)
                .into_iter()
                .next()
                .unwrap_or_else(Stack::empty)
        };
        self.report(SessionEvent::RecipeToast {
            station: first(display.station()),
            result: first(display.result()),
        });
    }
}
