//! The entity the camera follows and the post effects over the world: the player's own
//! (`LocalPlayer.activePostEffects`, from `ClientboundPostEffectsPacket`) and the one
//! seen through a spectated creeper's, spider's or enderman's eyes
//! (`GameRenderer.checkEntityPostEffect`), which F4 turns off and on.

/// `Minecraft`'s camera entity and `GameRenderer`'s post effects, as the game thread
/// keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct CameraState {
    /// `LocalPlayer.activePostEffects`: the ids as the server sent them, in order.
    pub post_effects: Vec<String>,
    /// `mainCamera.entity()` when it is not the player: the entity spectated.
    pub entity: Option<i32>,
    /// `spectatedEntityPostEffect` and `spectatedEntityEffectActive`.
    pub spectated: Option<&'static str>,
    pub spectated_active: bool,
    /// Presses of Toggle Spectator Shader Effects not read yet (`clickCount`).
    pub toggles: u32,
    /// Highlight Players (`keySpectatorOutlines`) is held.
    pub outlines_down: bool,
}

impl CameraState {
    /// `Minecraft.setCameraEntity`: `entity` (`None`: the player, or none) with its
    /// type's key; the spectated effect follows (`checkEntityPostEffect`).
    pub fn set_entity(&mut self, entity: Option<(i32, &str)>) {
        self.entity = entity.map(|(id, _)| id);
        self.spectated = entity.and_then(|(_, key)| spectated_effect(key));
        // (`setSpectatedEntityPostEffect` turns it on; `clear` turns it off.)
        self.spectated_active = self.spectated.is_some();
    }

    /// `GameRenderer.toggleSpectatorPostEffect`, for each press waiting
    /// (`handleKeybinds`).
    pub fn take_toggles(&mut self) {
        for _ in 0..std::mem::take(&mut self.toggles) {
            self.spectated_active = !self.spectated_active;
        }
    }

    /// The post effects asked for, in order (`GameRenderer.update`): the player's, then
    /// the spectated one while it is on.
    pub fn requested(&self) -> impl Iterator<Item = &str> {
        let spectated = self.spectated.filter(|_| self.spectated_active);
        self.post_effects
            .iter()
            .map(String::as_str)
            .chain(spectated)
    }

    /// The player and the level are gone (a reconfiguration): no camera entity, no
    /// player's effects, and `Minecraft.tick` clears the spectated effect with no level.
    pub fn level_gone(&mut self) {
        let (toggles, outlines_down) = (self.toggles, self.outlines_down);
        *self = CameraState {
            toggles,
            outlines_down,
            ..CameraState::default()
        };
    }
}

/// The post effect seen from an entity of this type (`checkEntityPostEffect`: a
/// `Creeper`, a `Spider` (cave spiders are spiders), an `EnderMan`).
pub(super) fn spectated_effect(key: &str) -> Option<&'static str> {
    match key {
        "minecraft:creeper" => Some("minecraft:creeper"),
        "minecraft:spider" | "minecraft:cave_spider" => Some("minecraft:spider"),
        "minecraft:enderman" => Some("minecraft:invert"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectating_gives_the_entitys_effect_and_f4_toggles_it() {
        let mut c = CameraState {
            post_effects: vec!["minecraft:blur".into()],
            ..CameraState::default()
        };
        c.set_entity(Some((7, "minecraft:cave_spider")));
        assert_eq!(c.entity, Some(7));
        assert_eq!(
            c.requested().collect::<Vec<_>>(),
            ["minecraft:blur", "minecraft:spider"]
        );
        c.toggles = 3;
        c.take_toggles();
        assert_eq!(c.requested().collect::<Vec<_>>(), ["minecraft:blur"]);
        assert_eq!(c.toggles, 0);
        c.toggles = 1;
        c.take_toggles();
        assert!(c.spectated_active);
        // Another kind of entity: none, and off (`clearSpectatedEntityPostEffect`).
        c.set_entity(Some((8, "minecraft:zombie")));
        assert_eq!((c.spectated, c.spectated_active), (None, false));
        // A toggle with none spectated turns nothing on that is drawn.
        c.toggles = 1;
        c.take_toggles();
        assert_eq!(c.requested().collect::<Vec<_>>(), ["minecraft:blur"]);
        // Back to a creeper: on again, whatever F4 left.
        c.set_entity(Some((9, "minecraft:creeper")));
        assert_eq!(c.requested().last(), Some("minecraft:creeper"));
        c.set_entity(Some((10, "minecraft:enderman")));
        assert_eq!(c.requested().last(), Some("minecraft:invert"));
        c.set_entity(None);
        assert_eq!((c.entity, c.spectated), (None, None));
        c.outlines_down = true;
        c.level_gone();
        assert_eq!(c.requested().count(), 0);
        assert!(c.outlines_down);
    }
}
