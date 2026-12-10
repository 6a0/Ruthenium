//! The spectator menu in place of the hotbar (`SpectatorGui.extractHotbar`,
//! `extractPage`, `extractSlot`) and the line above it (`extractAction`), with the
//! items' icons (`extractIcon` of `SpectatorMenu`'s close and scroll items, the two
//! teleport categories, `PlayerMenuItem` and `TeamSelectionItem`).

use std::sync::{Arc, LazyLock};

use ruthenium_javamath::mth;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_sim::spectator_menu::{SpectatorIcon, SpectatorSlot, spectator_alpha};

use super::text::{HudFace, Words};
use super::{HudLayout, white};

/// The items' sprites: close, scroll left and right, teleport to a player, to a team.
pub(super) const SPRITES: [&str; 5] = [
    "spectator/close",
    "spectator/scroll_left",
    "spectator/scroll_right",
    "spectator/teleport_to_player",
    "spectator/teleport_to_team",
];

/// The hotbar keys' names (`keyHotbarSlots[slot].getTranslatedKeyMessage()`): keybind
/// texts, which the HUD's language reads as the player has them bound.
static KEYS: LazyLock<[Arc<Tag>; 9]> = LazyLock::new(|| {
    std::array::from_fn(|slot| {
        let mut c = Compound::new();
        c.put("keybind", Tag::String(format!("key.hotbar.{}", slot + 1)));
        Arc::new(Tag::Compound(c))
    })
});

/// `ARGB.colorFromFloat` (`as8BitChannel`: `Mth.floor(v * 255.0F)` each).
fn colour_from_float(alpha: f32, red: f32, green: f32, blue: f32) -> u32 {
    let channel = |v: f32| (mth::floor_f32(v * 255.0) as u32) & 0xFF;
    channel(alpha) << 24 | channel(red) << 16 | channel(green) << 8 | channel(blue)
}

/// `ARGB.scaleRGB(color, scale)`: each colour channel scaled, the alpha kept.
fn scale_rgb(color: u32, scale: f32) -> u32 {
    let channel =
        |shift: u32| (((color >> shift & 0xFF) as f32 * scale) as i32).clamp(0, 255) as u32;
    color & 0xFF00_0000 | channel(16) << 16 | channel(8) << 8 | channel(0)
}

impl HudLayout {
    /// `SpectatorGui.extractHotbar`: the open menu's page, sliding down as it fades
    /// (the game thread closes it once it has faded, `menu.exit()`).
    pub(super) fn spectator_hotbar(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let Some(menu) = &v.hud.spectator_menu else {
            return;
        };
        let alpha = spectator_alpha(Some(menu.last_selection), v.now);
        if alpha <= 0.0 {
            return;
        }
        let centre = v.width / 2;
        let y = mth::floor_f32(v.height as f32 - 22.0 * alpha);
        // `extractPage`.
        let (s, colour) = (w.sprites, white(alpha));
        self.over
            .blit(&s.hotbar, s.texture, centre - 91, y, 182, 22, colour);
        if menu.selected >= 0 {
            let x = centre - 91 - 1 + menu.selected * 20;
            self.over
                .blit(&s.hotbar_selection, s.texture, x, y - 1, 24, 23, colour);
        }
        for (slot, item) in menu.slots.iter().enumerate() {
            let x = v.width / 2 - 90 + slot as i32 * 20 + 2;
            self.spectator_slot(w, slot, x, y + 3, alpha, item);
        }
    }

    /// `extractSlot`: the item's icon at `(x, y)`, a disabled one darker, and over an
    /// enabled one the name of the hotbar key that chooses it.
    fn spectator_slot(
        &mut self,
        w: &mut Words<'_, '_>,
        slot: usize,
        x: i32,
        y: i32,
        alpha: f32,
        item: &SpectatorSlot,
    ) {
        let brightness = if item.enabled { 1.0 } else { 0.25 };
        let tint = colour_from_float(alpha, brightness, brightness, brightness);
        let s = w.sprites;
        let sprite = |i: usize| &s.spectator[i];
        match &item.icon {
            SpectatorIcon::Empty => return,
            SpectatorIcon::Close => self.over.blit(sprite(0), s.texture, x, y, 16, 16, tint),
            SpectatorIcon::ScrollLeft => self.over.blit(sprite(1), s.texture, x, y, 16, 16, tint),
            SpectatorIcon::ScrollRight => self.over.blit(sprite(2), s.texture, x, y, 16, 16, tint),
            SpectatorIcon::TeleportToPlayer => {
                self.over.blit(sprite(3), s.texture, x, y, 16, 16, tint);
            }
            SpectatorIcon::TeleportToTeam => {
                self.over.blit(sprite(4), s.texture, x, y, 16, 16, tint);
            }
            // (A player's face is as bright whether it is enabled or not.)
            SpectatorIcon::Player(skin) => self.spectator_face(skin, x, y, white(alpha)),
            SpectatorIcon::Team { skin, colour } => {
                // `TeamColor.rgb()` has no alpha (`TextColor`'s value is 24 bits), and
                // `scaleRGB` keeps it: vanilla's ground behind the face is never seen.
                if let Some(rgb) = colour {
                    let ground = scale_rgb(*rgb, brightness);
                    if ground >> 24 != 0 {
                        self.over.fill(x + 1, y + 1, x + 15, y + 15, ground);
                    }
                }
                self.spectator_face(skin, x, y, tint);
            }
        }
        if alpha > 0.0 && item.enabled {
            let key = w.line(&KEYS[slot]);
            let at = x + 19 - 2 - key.width;
            self.styled(&key, [0, 0], 1, at, y + 6 + 3, white(alpha), true);
        }
    }

    /// `PlayerFaceExtractor.extractRenderState(graphics, skin, 2, 2, 12, color)` in the
    /// slot at `(x, y)`: the face with its hat layer, never upside down.
    fn spectator_face(
        &mut self,
        skin: &Arc<ruthenium_sim::avatar::SkinSource>,
        x: i32,
        y: i32,
        color: u32,
    ) {
        self.faces.push(HudFace {
            skin: skin.clone(),
            x: (x + 2) as f32,
            y: (y + 2) as f32,
            size: 12.0,
            hat: true,
            flipped: false,
            at: self.over.quads().len(),
            color,
        });
    }

    /// `SpectatorGui.extractAction`: over the slots, the selected item's name or the
    /// category's prompt, on its `textWithBackdrop` ground (Text Background).
    pub(super) fn spectator_action(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let Some(menu) = &v.hud.spectator_menu else {
            return;
        };
        let alpha = spectator_alpha(Some(menu.last_selection), v.now);
        if alpha <= 0.0 || !menu.line_shown {
            return;
        }
        let line = w.line(&menu.line);
        let x = (v.width - line.width) / 2;
        let y = v.height - 35;
        let color = white(alpha);
        let ground = v.options.chat.background_colour_for_opacity(0.0);
        self.backdrop(ground, [0, 0], 1, [x, y], line.width, color);
        self.styled(&line, [0, 0], 1, x, y, color, true);
    }
}

#[cfg(test)]
mod tests;
