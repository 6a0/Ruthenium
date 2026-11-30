//! What the chat screen's command suggestions read of the session
//! (`ClientSuggestionProvider` and `ClientPacketListener.getCommands`), kept by the game
//! thread and handed to the main thread, where the chat screen works them out as
//! vanilla does on its one thread: the server's commands, the players listed, the
//! teams, the levels, the registries and tags, the operator level, the server's chat
//! completions, and what the crosshair is on (each frame). The questions to the
//! server go out as `command_suggestion` packets, and its answers come back here.

use std::sync::{Arc, Mutex};

use ruthenium_protocol::commands::CommandTree;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::{RegistryEntry, RegistryTags};

use crate::command::{Source, Target};

/// The commands and the client's data, as of when they last changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuggestData {
    pub tree: Arc<CommandTree>,
    pub source: Source,
}

/// The server's answer to a question (`ClientboundCommandSuggestionsPacket`).
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestAnswer {
    pub id: i32,
    /// The range, in UTF-16 units of the command asked about.
    pub start: i32,
    pub length: i32,
    pub entries: Vec<(String, Option<Tag>)>,
}

/// What the game thread hands over.
#[derive(Debug, Default)]
pub struct Shared {
    pub data: Option<Arc<SuggestData>>,
    pub target: Target,
    pub answers: Vec<SuggestAnswer>,
}

/// The game thread's side.
#[derive(Debug, Default)]
pub(super) struct GameSuggest {
    pub shared: Arc<Mutex<Shared>>,
    tree: Arc<CommandTree>,
    levels: Vec<String>,
    completions: Source,
    tags: Vec<(String, crate::command::source::RegistryTags)>,
    dirty: bool,
    /// The player list's and the teams' revisions the data was made at.
    revs: (u64, u64),
}

fn lock(m: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl GameSuggest {
    /// Something the data is made from changed.
    pub fn changed(&mut self) {
        self.dirty = true;
    }

    /// `handleCommands`.
    pub fn set_tree(&mut self, tree: &CommandTree) {
        self.tree = Arc::new(tree.clone());
        self.dirty = true;
    }

    /// `ClientboundLoginPacket`'s levels.
    pub fn set_levels(&mut self, levels: &[String]) {
        self.levels = levels.to_vec();
        self.dirty = true;
    }

    /// `handleUpdateTags`: each registry sent has these tags now.
    pub fn set_tags(&mut self, tags: &[RegistryTags]) {
        for t in tags {
            let converted: Vec<(String, Vec<u32>)> = t
                .tags
                .iter()
                .map(|(name, ids)| {
                    (
                        name.clone(),
                        ids.iter().filter_map(|&i| u32::try_from(i).ok()).collect(),
                    )
                })
                .collect();
            match self.tags.iter_mut().find(|(r, _)| *r == t.registry) {
                Some((_, old)) => *old = converted,
                None => self.tags.push((t.registry.clone(), converted)),
            }
        }
        self.dirty = true;
    }

    /// `handleCustomChatCompletions`.
    pub fn completions(&mut self, action: i32, entries: &[String]) {
        self.completions.modify_completions(action, entries);
        self.dirty = true;
    }

    /// `handleCommandSuggestions`: for the main thread to match with its question.
    pub fn answer(&mut self, answer: SuggestAnswer) {
        lock(&self.shared).answers.push(answer);
    }

    /// What the crosshair is on, this frame.
    pub fn set_target(&mut self, target: Target) {
        let mut s = lock(&self.shared);
        if s.target != target {
            s.target = target;
        }
    }

    /// Makes the data again if anything it is made from changed.
    pub fn sync(
        &mut self,
        players: &crate::entity::PlayerInfos,
        teams: &crate::entity::Teams,
        registries: &[(String, Vec<RegistryEntry>)],
        permission_level: i32,
    ) {
        let revs = (players.rev(), teams.rev());
        let selectors = permission_level >= 2;
        let unchanged = !self.dirty
            && revs == self.revs
            && lock(&self.shared)
                .data
                .as_ref()
                .is_some_and(|d| d.source.selectors == selectors);
        if unchanged {
            return;
        }
        self.dirty = false;
        self.revs = revs;
        let source = Source {
            players: players.iter().map(|(_, p)| p.name.clone()).collect(),
            custom_completions: self.completions.custom_completions.clone(),
            teams: teams.suggest_names().map(str::to_owned).collect(),
            levels: self.levels.clone(),
            selectors,
            deny_restricted: false,
            registries: Arc::new(
                registries
                    .iter()
                    .map(|(r, e)| (r.clone(), e.iter().map(|x| x.id.clone()).collect()))
                    .collect(),
            ),
            tags: Arc::new(self.tags.clone()),
            // (The sound events the game has, as the sound manager's are when no pack
            // adds any.)
            sounds: Arc::new(
                ruthenium_data::v26_3::registries::SoundEvent::NAMES
                    .iter()
                    .map(|&s| s.to_owned())
                    .collect(),
            ),
            post_effects: Vec::new(),
            target: Target::None,
        };
        lock(&self.shared).data = Some(Arc::new(SuggestData {
            tree: self.tree.clone(),
            source,
        }));
    }

    /// The session goes back to configuration: the play listener's data goes.
    pub fn reset(&mut self) {
        self.completions = Source::default();
        self.tree = Arc::default();
        self.dirty = true;
        let mut s = lock(&self.shared);
        s.data = None;
        s.answers.clear();
    }
}
