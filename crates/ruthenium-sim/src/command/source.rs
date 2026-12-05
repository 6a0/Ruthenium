//! What the client's suggestions are made from (`ClientSuggestionProvider`): the
//! players listed, the teams, the levels, the registries and tags the server sent and
//! the client's own, the sounds and post effects the resources have, the server's
//! chat completions, and what the crosshair is on.

use std::sync::Arc;

use ruthenium_data::v26_3::registries as data;

/// A registry's tags: each tag's id and its elements' ids.
pub type RegistryTags = Vec<(String, Vec<u32>)>;

/// The post effects there are (`ShaderManager.getAvailablePostEffects`, the post chains
/// loaded): vanilla's five, which Ruthenium draws with its own shaders. A pack's
/// `post_effect` files are never read (PLAN D5), so they add none and change none.
pub const POST_EFFECTS: [&str; 5] = [
    "minecraft:blur",
    "minecraft:creeper",
    "minecraft:entity_outline",
    "minecraft:invert",
    "minecraft:spider",
];

/// What the crosshair is on (`Minecraft.hitResult`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Target {
    #[default]
    None,
    /// A block: its position and the point hit.
    Block { pos: [i32; 3], location: [f64; 3] },
    /// An entity, by UUID.
    Entity(u128),
}

/// `ClientSuggestionProvider`'s data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    /// `getOnlinePlayerNames`: the player list's names.
    pub players: Vec<String>,
    /// The server's chat completions (`customCompletionSuggestions`), each once.
    pub custom_completions: Vec<String>,
    /// `getAllTeams`.
    pub teams: Vec<String>,
    /// `levels`: the dimensions the server named.
    pub levels: Vec<String>,
    /// The player may use selectors (`Permissions.COMMANDS_ENTITY_SELECTORS`: an
    /// operator level of 2 or more).
    pub selectors: bool,
    /// Nodes only players allowed restricted commands may use are left out (`canUse`).
    /// The client's own provider is allowed them (`ALLOW_RESTRICTED_COMMANDS`); the
    /// check of a command from a dialog or a click parses once without them
    /// (`ClientPacketListener.verifyCommand`).
    pub deny_restricted: bool,
    /// The registries the server sent, with their elements in order.
    pub registries: Arc<Vec<(String, Vec<String>)>>,
    /// Each registry's tags and their elements' ids.
    pub tags: Arc<Vec<(String, RegistryTags)>>,
    /// `getAvailableSounds`.
    pub sounds: Arc<Vec<String>>,
    /// `getAvailablePostEffects`.
    pub post_effects: Vec<String>,
    pub target: Target,
}

impl Source {
    /// The registry's elements, if the client has it: a built-in one, or one the
    /// server sent (`registryAccess().lookup`).
    pub fn elements(&self, registry: &str) -> Option<Vec<&str>> {
        if let Some(r) = data::registry(registry) {
            return Some(r.entries.to_vec());
        }
        self.registries
            .iter()
            .find(|(name, _)| name == registry)
            .map(|(_, e)| e.iter().map(String::as_str).collect())
    }

    pub fn has_registry(&self, registry: &str) -> bool {
        data::registry(registry).is_some() || self.registries.iter().any(|(n, _)| n == registry)
    }

    fn tags_of(&self, registry: &str) -> &[(String, Vec<u32>)] {
        self.tags
            .iter()
            .find(|(name, _)| name == registry)
            .map_or(&[], |(_, t)| t.as_slice())
    }

    /// `listTagIds`.
    pub fn tag_names(&self, registry: &str) -> Vec<&str> {
        self.tags_of(registry)
            .iter()
            .map(|(n, _)| n.as_str())
            .collect()
    }

    /// A tag's elements, if the registry has it.
    pub fn tag_members(&self, registry: &str, tag: &str) -> Option<&[u32]> {
        self.tags_of(registry)
            .iter()
            .find(|(n, _)| n == tag)
            .map(|(_, m)| m.as_slice())
    }

    pub fn has_tag(&self, registry: &str, tag: &str) -> bool {
        self.tag_members(registry, tag).is_some()
    }

    /// `getCustomTabSuggestions`: the players' names, and the server's completions.
    pub fn custom_tab_suggestions(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.players.iter().map(String::as_str).collect();
        for c in &self.custom_completions {
            if !out.contains(&c.as_str()) {
                out.push(c);
            }
        }
        out
    }

    /// `modifyCustomCompletions`: 0 adds, 1 removes, 2 sets.
    pub fn modify_completions(&mut self, action: i32, entries: &[String]) {
        match action {
            1 => self.custom_completions.retain(|c| !entries.contains(c)),
            2 => {
                self.custom_completions.clear();
                self.add_completions(entries);
            }
            _ => self.add_completions(entries),
        }
    }

    fn add_completions(&mut self, entries: &[String]) {
        for e in entries {
            if !self.custom_completions.contains(e) {
                self.custom_completions.push(e.clone());
            }
        }
    }
}
