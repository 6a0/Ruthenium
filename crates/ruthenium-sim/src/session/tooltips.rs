//! The tooltip of the stack under the pointer on a container screen
//! (`AbstractContainerScreen.extractTooltip`, `getTooltipFromContainerItem`), with the
//! lines the creative inventory adds to it, and the Advanced Tooltips option
//! (`options.advancedItemTooltips`, the debug key's F3 + H).

use std::sync::{Arc, Mutex};

use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::RegistryTags;

use super::{Game, Session, lock};
use crate::item::Stack;
use crate::item_name::{styled_name, translation};
use crate::menu::creative::tabs::TabType;
use crate::tooltip;

/// The creative inventory's own slots: five rows of nine, before the hotbar's.
const CREATIVE_SLOTS: usize = 45;

/// The tooltip of the stack under the pointer, as a container screen shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemTooltip {
    /// The slot it is of.
    pub slot: usize,
    /// A text component a line.
    pub lines: Vec<Arc<Tag>>,
    /// The sprites it is drawn with, if the stack names any (`tooltip_style`).
    pub style: Option<String>,
    /// What the stack holds, if it is a container whose lines list anything: for
    /// Ruthenium's Container Preview to draw in their place.
    pub contents: Option<Arc<tooltip::Contents>>,
    /// A bundle's picture (`BundleItem.getTooltipImage`), which goes under its name.
    pub bundle: Option<Arc<tooltip::bundle::Bundle>>,
}

/// What a tooltip was made of: the same again is the same tooltip.
#[derive(Debug, Clone, PartialEq)]
struct Made {
    stack: Stack,
    slot: usize,
    advanced: bool,
    details: bool,
    /// The registries and items it read.
    data: usize,
    attack_speed: u64,
    tick_rate: u32,
    /// The stack of a bundle picked out with the wheel, or -1.
    bundle_selected: i32,
    /// On the creative screen: whether the slot is one of the tab's own, the selected
    /// tab, the configuration the tabs were built for, and the tags a search names.
    creative: Option<(bool, usize, u64, Vec<String>)>,
}

/// The session's tooltip options and the tooltip it last made.
#[derive(Debug)]
pub(super) struct Tooltips {
    advanced: bool,
    /// A development switch: off, a tooltip is the stack's name alone.
    details: bool,
    last: Mutex<Option<(Made, Arc<ItemTooltip>)>>,
}

impl Default for Tooltips {
    fn default() -> Tooltips {
        Tooltips {
            advanced: false,
            details: true,
            last: Mutex::new(None),
        }
    }
}

/// What the creative inventory adds under a stack's name
/// (`CreativeModeInventoryScreen.getTooltipFromContainerItem`): nothing for a tab's own
/// stack (`own`) in a tab of one category; else the titles of the tabs that have the
/// stack, in blue, and under them, for the search tab's own stacks, the searched tags
/// the stack is in (`tags`), the last first, in dark purple. All of them go under the
/// name, so the lines that list a container's `contents` come after them.
fn creative_lines<'a>(
    lines: &mut Vec<Tag>,
    contents: Option<&mut tooltip::Contents>,
    selected: TabType,
    own: bool,
    tags: impl Iterator<Item = &'a str>,
    tabs: impl Iterator<Item = &'a Tag>,
) {
    if lines.is_empty() || (selected == TabType::Category && own) {
        return;
    }
    let before = lines.len();
    if selected == TabType::Search && own {
        for tag in tags {
            let line = Tag::String(format!("#{tag}"));
            lines.insert(1, tooltip::coloured(line, "dark_purple"));
        }
    }
    for (i, title) in tabs.enumerate() {
        lines.insert(1 + i, tooltip::coloured(title.clone(), "blue"));
    }
    if let Some(c) = contents {
        let added = lines.len() - before;
        c.lines = c.lines.start + added..c.lines.end + added;
    }
}

impl Session {
    /// The Advanced Tooltips option, and whether tooltips say more than a name (they do
    /// unless a development switch says otherwise).
    pub fn tooltip_set_options(&self, advanced: bool, details: bool) {
        lock(&self.input).tooltip_options = Some((advanced, details));
    }

    /// The debug key changed the Advanced Tooltips option to `advanced`: the chat says
    /// so (`KeyboardHandler.handleDebugKeys`).
    pub fn tooltip_announce(&self, advanced: bool) {
        lock(&self.input).tooltip_announce = Some(advanced);
    }
}

impl Game {
    /// Whether tooltips are advanced (the option, or F3 + H).
    pub(super) fn tooltips_advanced(&self) -> bool {
        self.tooltips.advanced
    }

    /// The frame's tooltip options, and the debug key's line in the chat.
    pub(super) fn tooltip_input(&mut self, options: Option<(bool, bool)>, announce: Option<bool>) {
        if let Some((advanced, details)) = options {
            self.tooltips.advanced = advanced;
            self.tooltips.details = details;
        }
        if let Some(on) = announce {
            // `debugFeedbackTranslated`: "[Debug]:" in bold yellow, then what happened.
            let key = if on {
                "debug.advanced_tooltips.on"
            } else {
                "debug.advanced_tooltips.off"
            };
            let prefix = tooltip::flagged(
                tooltip::coloured(translation("debug.prefix", Vec::new()), "yellow"),
                "bold",
            );
            let mut line = ruthenium_protocol::nbt::Compound::new();
            line.put("text", Tag::String(String::new()));
            let said = vec![
                prefix,
                Tag::String(" ".into()),
                translation(key, Vec::new()),
            ];
            line.put("extra", Tag::List(said));
            self.hud_text
                .client_message(self.hud.ticks(), Tag::Compound(line));
        }
    }

    /// The registries tooltips read, from the configuration that just ended.
    pub(super) fn tooltip_configure(&mut self) {
        let Some(physics) = &mut self.physics else {
            return;
        };
        let registries = tooltip::Registries::resolve(
            &self.configured.registries,
            &self.configured.tags,
            &physics.registries,
        );
        Arc::make_mut(&mut physics.items).tooltip.registries = Arc::new(registries);
    }

    /// The enchantments' tags tooltips read, as the server changed them.
    pub(super) fn tooltip_tags(&mut self, tags: &[RegistryTags]) {
        let Some(physics) = &mut self.physics else {
            return;
        };
        if !tags.iter().any(|t| t.registry == "minecraft:enchantment") {
            return;
        }
        let items = Arc::make_mut(&mut physics.items);
        Arc::make_mut(&mut items.tooltip.registries).set_tags(tags);
    }

    /// The tooltip of the stack in the slot under the pointer, when nothing is carried
    /// or its picture is a bundle's (`showTooltipWithItemInHand`). `bundle_selected` is
    /// the stack of a bundle the wheel picked out there, or -1.
    pub(super) fn tooltip_view(
        &self,
        hovered: Option<usize>,
        stacks: &[Stack],
        carried: &Stack,
        bundle_selected: i32,
    ) -> Option<Arc<ItemTooltip>> {
        let slot = hovered?;
        let stack = stacks.get(slot).filter(|s| !s.is_empty())?;
        let items = &self.physics.as_ref()?.items;
        if !tooltip::bundle::tooltip_shown(carried, stack, items) {
            return None;
        }
        let w = self.world.as_ref()?;
        let state = &self.creative.state;
        let creative = state.screen.as_ref().map(|s| {
            // (`CustomCreativeSlot`: a slot of the tab's own, not of the inventory.)
            let own = state.selected_type() != TabType::Inventory && slot < CREATIVE_SLOTS;
            let tags = s.visible_tags.clone();
            (own, state.selected(), self.creative.configuration, tags)
        });
        let attack_speed = w.player.attributes.attack_speed.base;
        let made = Made {
            stack: stack.clone(),
            slot,
            advanced: self.tooltips.advanced,
            details: self.tooltips.details,
            data: Arc::as_ptr(items) as usize,
            attack_speed: attack_speed.to_bits(),
            tick_rate: w.tick_rate_manager.tick_rate().to_bits(),
            bundle_selected,
            creative,
        };
        let mut last = lock(&self.tooltips.last);
        if let Some((of, tooltip)) = &*last
            && *of == made
        {
            return Some(tooltip.clone());
        }
        let own = made.creative.as_ref().is_some_and(|c| c.0);
        let cx = tooltip::Context {
            items,
            advanced: made.advanced,
            creative: own,
            // (The base attack damage is the player's own of the game: the server
            // has no reason to send another, and it is not kept.)
            player: Some((1.0, attack_speed)),
            tick_rate: w.tick_rate_manager.tick_rate(),
        };
        let (mut lines, mut contents) = if made.details {
            tooltip::lines_and_contents(stack, &cx)
        } else {
            (vec![styled_name(stack)], None)
        };
        if lines.is_empty() {
            *last = None;
            return None;
        }
        // `CreativeModeInventoryScreen.getTooltipFromContainerItem`: but for a tab's
        // own stacks in a tab of one category, the tabs that have the stack are named
        // under its name; the search tab names the searched tags it is in, before them.
        if let Some((_, _, _, searched)) = &made.creative {
            let tags = searched
                .iter()
                .filter(|tag| self.item_tags.is(stack, tag))
                .map(String::as_str);
            let tabs = (state.tabs.shown())
                .filter(|(_, tab)| tab.kind != TabType::Search && tab.contains(stack))
                .map(|(_, tab)| &*tab.title);
            let selected = state.selected_type();
            creative_lines(&mut lines, contents.as_mut(), selected, own, tags, tabs);
        }
        let tooltip = Arc::new(ItemTooltip {
            slot,
            lines: lines.into_iter().map(Arc::new).collect(),
            style: tooltip::style(stack),
            contents: contents.map(Arc::new),
            bundle: tooltip::bundle::bundle(stack, items, bundle_selected).map(Arc::new),
        });
        *last = Some((made, tooltip.clone()));
        Some(tooltip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Tag]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                Tag::String(s) => s.clone(),
                Tag::Compound(c) => format!(
                    "{}:{}",
                    c.string("color").unwrap_or("-"),
                    c.string("text").unwrap_or("?")
                ),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn the_creative_inventory_names_tabs_and_searched_tags() {
        let name = || vec![Tag::String("Name".into()), Tag::String("more".into())];
        let titles = [Tag::String("Combat".into()), Tag::String("Tools".into())];
        let tags = ["c:first", "c:second"];
        let made = |selected, own| {
            let mut lines = name();
            // (As if "more" listed what a container holds: it still does after.)
            let mut contents = tooltip::Contents {
                slots: Vec::new(),
                columns: 9,
                lines: 1..2,
                more: None,
            };
            let (tags, tabs) = (tags.into_iter(), titles.iter());
            creative_lines(&mut lines, Some(&mut contents), selected, own, tags, tabs);
            assert_eq!(contents.lines, lines.len() - 1..lines.len());
            text(&lines)
        };
        // A category's own stacks: as they are.
        assert_eq!(made(TabType::Category, true), ["Name", "more"]);
        // The hotbar's under a category, and anything in the inventory tab: the tabs
        // that have the stack, in their order, under the name.
        let tabs = ["Name", "blue:Combat", "blue:Tools", "more"];
        assert_eq!(made(TabType::Category, false), tabs);
        assert_eq!(made(TabType::Inventory, false), tabs);
        assert_eq!(made(TabType::Search, false), tabs);
        // The search tab's own: the searched tags too, under the tabs, the last first.
        assert_eq!(
            made(TabType::Search, true),
            [
                "Name",
                "blue:Combat",
                "blue:Tools",
                "dark_purple:#c:second",
                "dark_purple:#c:first",
                "more"
            ]
        );
        // A tooltip that is hidden stays so.
        let mut none = Vec::new();
        creative_lines(
            &mut none,
            None,
            TabType::Search,
            true,
            tags.into_iter(),
            titles.iter(),
        );
        assert!(none.is_empty());
    }
}
