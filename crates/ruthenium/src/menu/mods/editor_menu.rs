//! The HUD editor's menu and its keys without a mouse.
//!
//! The right button (or the menu key, or Shift+F10) opens a small menu: on a module, what
//! can be done to the selection (show or hide it, its settings, larger, smaller, put it
//! back); on empty space, the editor's own (select all, the grid, the panel, undo, redo,
//! put every module back). Each row names its key.
//!
//! Without a mouse: Tab and Shift+Tab select the modules one by one in reading order,
//! Enter takes the selected module's rows on the panel (and Escape leaves them), Space
//! shows or hides the selection, + and - make it larger or smaller (finer with Control),
//! the arrows nudge it, and Escape lets go of the selection before it closes the editor.

use std::time::Instant;

use ruthenium_mods::place::{SCALE_FINE_STEP, SCALE_STEP};
use ruthenium_ui::modern::context_menu::{ContextMenu, MenuItem};
use ruthenium_ui::modern::{HudPanelEvent, Key as MenuKey};

use super::super::{
    Menu, SCANCODE_ESCAPE, SCANCODE_KP_ENTER, SCANCODE_RETURN, SCANCODE_SPACE, SCANCODE_TAB,
};
use super::super::{SCANCODE_DOWN, SCANCODE_UP};

const SCANCODE_MINUS: u32 = 45;
const SCANCODE_EQUALS: u32 = 46;
const SCANCODE_F10: u32 = 67;
const SCANCODE_KP_MINUS: u32 = 86;
const SCANCODE_KP_PLUS: u32 = 87;
/// The menu key (`SDL_SCANCODE_APPLICATION`).
const SCANCODE_APPLICATION: u32 = 101;

/// What a row of the editor's menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::menu) enum EditorItem {
    Toggle,
    Settings,
    Larger,
    Smaller,
    Reset,
    SelectAll,
    Grid,
    Panel,
    Undo,
    Redo,
    ResetAll,
}

/// The editor's menu while it is open: what it shows, and what each row does.
#[derive(Debug, Clone)]
pub(in crate::menu) struct EditorMenu {
    pub(in crate::menu) menu: ContextMenu,
    pub(in crate::menu) items: Vec<EditorItem>,
}

impl Menu {
    /// Opens the editor's menu at `at` (UI units; `None`: a key opened it, by the
    /// selection or in the middle), for the module at `point` (GUI units) and what is
    /// selected with it, else the editor's own.
    pub(in crate::menu) fn hud_editor_menu_open(
        &mut self,
        at: Option<(f32, f32)>,
        point: Option<[f32; 2]>,
    ) {
        let Some(scale) = self.scale else { return };
        let m = &mut self.mods;
        let keyboard = at.is_none();
        let ours = m.editor.menu_target(point, &m.layout);
        let mut rows: Vec<(String, &'static str, bool, EditorItem)> = Vec::new();
        if ours {
            let selection = m.editor.selection();
            let shown = selection
                .first()
                .is_some_and(|&first| m.profile.state(first).enabled);
            let one = selection.len() == 1;
            let label = if shown { "Hide" } else { "Show" };
            rows.extend([
                (label.into(), "Space", true, EditorItem::Toggle),
                ("Settings".into(), "Enter", one, EditorItem::Settings),
                ("Larger".into(), "+", true, EditorItem::Larger),
                ("Smaller".into(), "-", true, EditorItem::Smaller),
                ("Reset".into(), "R", true, EditorItem::Reset),
            ]);
        } else {
            let grid = self.settings.settings.hud_editor.grid;
            let panel = m.panel.as_ref().is_some_and(|p| !p.hidden());
            rows.extend([
                ("Select All".into(), "Ctrl+A", true, EditorItem::SelectAll),
                (
                    if grid { "Hide Grid" } else { "Show Grid" }.into(),
                    "G",
                    true,
                    EditorItem::Grid,
                ),
                (
                    if panel { "Hide Panel" } else { "Show Panel" }.into(),
                    "H",
                    true,
                    EditorItem::Panel,
                ),
                (
                    "Undo".into(),
                    "Ctrl+Z",
                    m.editor.can_undo(),
                    EditorItem::Undo,
                ),
                (
                    "Redo".into(),
                    "Ctrl+Y",
                    m.editor.can_redo(),
                    EditorItem::Redo,
                ),
                ("Reset All".into(), "", true, EditorItem::ResetAll),
            ]);
        }
        let at = at.unwrap_or_else(|| {
            // Under the selection's box, else in the middle.
            let (kx, ky) = (scale.width / m.gui[0], scale.height / m.gui[1]);
            let boxed = m
                .layout
                .placed
                .iter()
                .filter(|p| m.editor.selection().contains(&p.module))
                .map(|p| p.rect)
                .reduce(|a, b| {
                    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                    ruthenium_mods::place::Rect {
                        x,
                        y,
                        w: a.right().max(b.right()) - x,
                        h: a.bottom().max(b.bottom()) - y,
                    }
                });
            boxed.map_or((0.5 * scale.width, 0.5 * scale.height), |r| {
                (r.x * kx, r.bottom() * ky + 6.0)
            })
        });
        let items: Vec<MenuItem> = rows
            .iter()
            .map(|(label, key, enabled, _)| MenuItem {
                label,
                key,
                enabled: *enabled,
            })
            .collect();
        let mut menu = ContextMenu::new(scale, &self.fonts, at, &items);
        menu.set_reduce_motion(self.settings.settings.reduce_motion);
        if keyboard {
            menu.focus_first();
        }
        self.mods.context = Some(EditorMenu {
            menu,
            items: rows.iter().map(|r| r.3).collect(),
        });
    }

    /// A key while the editor's menu is open: Up, Down and Tab move along it, Enter or
    /// Space chooses, Escape closes it. Whether the key was the menu's (any other key
    /// closes it and does what it does).
    pub(in crate::menu) fn hud_editor_menu_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        shift: bool,
    ) -> bool {
        let Some(c) = &mut self.mods.context else {
            return false;
        };
        let key = match scancode {
            SCANCODE_UP => MenuKey::Previous,
            SCANCODE_DOWN => MenuKey::Next,
            SCANCODE_TAB if shift => MenuKey::Previous,
            SCANCODE_TAB => MenuKey::Next,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => MenuKey::Activate,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE => return true,
            SCANCODE_ESCAPE => {
                if down {
                    self.mods.context = None;
                }
                return true;
            }
            _ => {
                if down {
                    self.mods.context = None;
                }
                return false;
            }
        };
        if let Some(i) = c.menu.key(key, down) {
            let item = c.items[i];
            self.mods.context = None;
            self.hud_editor_do(item);
        }
        true
    }

    /// The left button on the editor's menu, at `(ux, uy)` (UI units): a row chosen
    /// as it goes up; down off the menu, the menu closes (and the press does nothing
    /// else). Whether the menu was open.
    pub(in crate::menu) fn hud_editor_menu_button(&mut self, down: bool, ux: f32, uy: f32) -> bool {
        let Some(c) = &mut self.mods.context else {
            return false;
        };
        if down {
            if c.menu.covers(ux, uy) {
                c.menu.mouse_down(ux, uy);
            } else {
                self.mods.context = None;
            }
            return true;
        }
        if let Some(i) = c.menu.mouse_up(ux, uy) {
            let item = c.items[i];
            self.mods.context = None;
            self.clicks += 1;
            self.hud_editor_do(item);
        }
        true
    }

    /// The editor's keys of their own, as one goes down (not the panel's, nor the menu's):
    /// Tab, Enter, Space, + and -, the menu key. Whether it was one.
    pub(in crate::menu) fn hud_editor_more_keys(
        &mut self,
        scancode: u32,
        repeat: bool,
        shift: bool,
        shortcut: bool,
    ) -> bool {
        let fine = shortcut || self.held_any(&super::CTRL);
        let m = &mut self.mods;
        match scancode {
            SCANCODE_TAB if !shortcut => m.editor.select_next(!shift, &m.layout),
            SCANCODE_RETURN | SCANCODE_KP_ENTER if !repeat => {
                self.hud_editor_do(EditorItem::Settings)
            }
            SCANCODE_SPACE if !repeat => self.hud_editor_do(EditorItem::Toggle),
            SCANCODE_EQUALS | SCANCODE_KP_PLUS => self.hud_editor_scale_by(1.0, fine),
            SCANCODE_MINUS | SCANCODE_KP_MINUS => self.hud_editor_scale_by(-1.0, fine),
            SCANCODE_APPLICATION if !repeat => self.hud_editor_menu_open(None, None),
            SCANCODE_F10 if shift && !repeat => self.hud_editor_menu_open(None, None),
            _ => return false,
        }
        true
    }

    /// The selection a step larger (`way` 1) or smaller (-1), a finer one with `fine`.
    fn hud_editor_scale_by(&mut self, way: f32, fine: bool) {
        let step = if fine { SCALE_FINE_STEP } else { SCALE_STEP };
        let m = &mut self.mods;
        if m.editor.selection().is_empty() {
            return;
        }
        m.editor.scale(None, way * step, &m.layout, &mut m.profile);
        m.changed = Some(Instant::now());
    }

    /// Does what a row of the editor's menu (or its key) does.
    pub(in crate::menu) fn hud_editor_do(&mut self, item: EditorItem) {
        let m = &mut self.mods;
        match item {
            EditorItem::Toggle => {
                if m.editor.selection().is_empty() {
                    return;
                }
                m.editor.toggle(None, &m.layout, &mut m.profile);
            }
            // The selected module's rows on the panel take the keys; nothing selected,
            // the search does.
            EditorItem::Settings => {
                if m.editor.selected().is_none() {
                    if m.editor.selection().is_empty() {
                        self.hud_editor_search();
                    }
                    return;
                }
                self.hud_editor_sync();
                let Some(panel) = &mut self.mods.panel else {
                    return;
                };
                let hidden = panel.hidden();
                if panel.focus_rows() && hidden {
                    self.hud_editor_panel_event(HudPanelEvent::Shown(true));
                }
                return;
            }
            EditorItem::Larger => return self.hud_editor_scale_by(1.0, false),
            EditorItem::Smaller => return self.hud_editor_scale_by(-1.0, false),
            EditorItem::Reset => m.editor.reset(&mut m.profile),
            EditorItem::SelectAll => return m.editor.select_all(&m.layout),
            EditorItem::Grid => {
                let on = !self.settings.settings.hud_editor.grid;
                return self.hud_editor_grid(Some(on), None);
            }
            EditorItem::Panel => {
                let Some(panel) = &mut m.panel else { return };
                let shown = panel.hidden();
                panel.set_hidden(!shown);
                return self.hud_editor_panel_event(HudPanelEvent::Shown(shown));
            }
            EditorItem::Undo => {
                m.editor.undo(&mut m.profile);
            }
            EditorItem::Redo => {
                m.editor.redo(&mut m.profile);
            }
            EditorItem::ResetAll => m.editor.reset_all(&mut m.profile),
        }
        self.mods.changed = Some(Instant::now());
    }
}
