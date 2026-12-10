//! The client's advancements (`ClientAdvancements`): the tree the server sends
//! (`AdvancementTree`, `AdvancementNode`, each where the server's `TreeNodePosition` put
//! it), each one's progress (`AdvancementProgress`), and the toasts a packet earns
//! (`ClientAdvancements.update`, ClientAdvancements.java:34-81). The game thread keeps it
//! and publishes [`AdvancementsView`] for the advancements screen.

use std::collections::HashMap;
use std::sync::Arc;

use ruthenium_protocol::advancement::{AdvancementType, CriteriaProgress, UpdateAdvancements};
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::nbt::Tag;

use crate::item::Stack;

/// `DisplayInfo` as drawn: the icon made a stack.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub title: Arc<Tag>,
    pub description: Arc<Tag>,
    /// `icon().create()`.
    pub icon: Stack,
    pub frame: AdvancementType,
    /// The root's background id (`minecraft:gui/advancements/backgrounds/stone`).
    pub background: Option<Arc<str>>,
    pub show_toast: bool,
    pub hidden: bool,
}

/// `AdvancementNode`: an advancement in the tree, where it is laid out, and its
/// children (the ids, in the order they came).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Node {
    pub id: Arc<str>,
    pub parent: Option<Arc<str>>,
    pub display: Option<Arc<Display>>,
    /// `AdvancementRequirements`: every list needs one of its criteria done.
    pub requirements: Arc<[Vec<String>]>,
    pub x: f32,
    pub y: f32,
    /// The children's ids, in the order they came.
    pub children: Vec<Arc<str>>,
}

/// `AdvancementProgress`: the criteria the server sent, and the requirements they were
/// last measured against (`update`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Progress {
    /// Each criterion, done or not (`CriterionProgress.obtained`, epoch ms).
    criteria: Vec<(String, Option<i64>)>,
    requirements: Arc<[Vec<String>]>,
}

impl Progress {
    pub fn new(criteria: CriteriaProgress) -> Progress {
        Progress {
            criteria,
            requirements: Arc::from(Vec::new()),
        }
    }

    /// `update`: the criteria the requirements don't name go, the ones they name and
    /// the server didn't send come in, not done.
    pub fn update(&mut self, requirements: &Arc<[Vec<String>]>) {
        let named = |n: &str| requirements.iter().any(|set| set.iter().any(|c| c == n));
        self.criteria.retain(|(n, _)| named(n));
        for set in requirements.iter() {
            for name in set {
                if !self.criteria.iter().any(|(n, _)| n == name) {
                    self.criteria.push((name.clone(), None));
                }
            }
        }
        self.requirements = requirements.clone();
    }

    fn criterion_done(&self, name: &str) -> bool {
        self.criteria
            .iter()
            .any(|(n, done)| n == name && done.is_some())
    }

    /// `AdvancementRequirements.count`: the lists with a criterion done.
    fn completed(&self) -> i32 {
        self.requirements
            .iter()
            .filter(|set| set.iter().any(|c| self.criterion_done(c)))
            .count() as i32
    }

    /// `isDone`: every list has a criterion done (never without requirements).
    pub fn is_done(&self) -> bool {
        !self.requirements.is_empty()
            && self
                .requirements
                .iter()
                .all(|set| set.iter().any(|c| self.criterion_done(c)))
    }

    /// `getPercent`: 0 without criteria.
    pub fn percent(&self) -> f32 {
        if self.criteria.is_empty() {
            return 0.0;
        }
        self.completed() as f32 / self.requirements.len() as f32
    }

    /// `getProgressText`'s numbers (`advancements.progress`: done of all), only with
    /// criteria and more than one requirement.
    pub fn text(&self) -> Option<(i32, i32)> {
        let total = self.requirements.len() as i32;
        (!self.criteria.is_empty() && total > 1).then(|| (self.completed(), total))
    }
}

/// What the advancements screen reads of one advancement's progress.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProgressView {
    pub percent: f32,
    pub done: bool,
    pub text: Option<(i32, i32)>,
}

impl From<&Progress> for ProgressView {
    fn from(p: &Progress) -> ProgressView {
        ProgressView {
            percent: p.percent(),
            done: p.is_done(),
            text: p.text(),
        }
    }
}

/// The tree and the progress as the game thread last published them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AdvancementsView {
    /// Counts updates: each `update_advancements` (and a new login) makes a new one
    /// (`onAdvancementsUpdated`).
    pub generation: u64,
    /// Counts the resets (`onAdvancementsCleared`).
    pub resets: u64,
    /// In the tree's order (`AdvancementTree.nodes`, a linked map).
    pub nodes: Vec<Node>,
    /// By id: progress the server sent, of advancements in the tree or no longer.
    pub progress: HashMap<Arc<str>, ProgressView>,
}

impl AdvancementsView {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| &*n.id == id)
    }

    /// `AdvancementNode.root`.
    pub fn root_of<'a>(&'a self, node: &'a Node) -> &'a Node {
        let mut n = node;
        // (A cycle can't be built, as a parent comes first; still bounded.)
        for _ in 0..self.nodes.len() {
            match n.parent.as_deref().and_then(|p| self.node(p)) {
                Some(p) => n = p,
                None => break,
            }
        }
        n
    }
}

/// `ClientAdvancements`, less the listener and the selected tab (the screen's side).
#[derive(Debug, Default)]
pub struct ClientAdvancements {
    /// The ids in the order they were inserted (`Object2ObjectLinkedOpenHashMap`).
    order: Vec<Arc<str>>,
    nodes: HashMap<Arc<str>, Node>,
    progress: HashMap<Arc<str>, Progress>,
    generation: u64,
    resets: u64,
}

impl ClientAdvancements {
    /// A new connection's (`new ClientAdvancements` with each `ClientPacketListener`).
    pub fn reset(&mut self) {
        let (generation, resets) = (self.generation, self.resets);
        *self = ClientAdvancements {
            generation: generation + 1,
            resets: resets + 1,
            ..ClientAdvancements::default()
        };
    }

    pub fn get(&self, id: &str) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// `ClientAdvancements.update`: `icon` makes the stacks; what comes back is the
    /// toasts it shows (`AdvancementToast`), in the order vanilla adds them.
    pub fn update(
        &mut self,
        packet: UpdateAdvancements,
        icon: impl Fn(&ItemStack) -> Stack,
    ) -> Vec<Arc<Display>> {
        if packet.reset {
            self.order.clear();
            self.nodes.clear();
            self.progress.clear();
            self.resets += 1;
        }
        self.generation += 1;
        for id in &packet.removed {
            if self.nodes.contains_key(id.as_str()) {
                self.remove(id);
            } else if crate::menu::log_enabled() {
                eprintln!(
                    "[advancements] told to remove advancement {id} but I don't know what that is"
                );
            }
        }
        let added: Vec<(Node, f32, f32)> = packet
            .added
            .into_iter()
            .map(|p| {
                let a = p.advancement;
                let display = a.display.map(|d| {
                    Arc::new(Display {
                        title: Arc::new(d.title),
                        description: Arc::new(d.description),
                        icon: icon(&d.icon),
                        frame: d.frame,
                        background: d.background.map(Arc::from),
                        show_toast: d.show_toast,
                        hidden: d.hidden,
                    })
                });
                let node = Node {
                    id: Arc::from(a.id),
                    parent: a.parent.map(Arc::from),
                    display,
                    requirements: Arc::from(a.requirements),
                    x: 0.0,
                    y: 0.0,
                    children: Vec::new(),
                };
                (node, p.x, p.y)
            })
            .collect();
        let at: Vec<(Arc<str>, f32, f32)> = added
            .iter()
            .map(|(n, x, y)| (n.id.clone(), *x, *y))
            .collect();
        self.add_all(added.into_iter().map(|(n, ..)| n).collect());
        for (id, x, y) in at {
            if let Some(n) = self.nodes.get_mut(&id) {
                n.x = x;
                n.y = y;
            }
        }
        let mut toasts = Vec::new();
        let order = java_hash_map_order(packet.progress.iter().map(|(id, _)| id.as_str()));
        let mut progress: Vec<Option<(String, CriteriaProgress)>> =
            packet.progress.into_iter().map(Some).collect();
        for i in order {
            let Some((id, criteria)) = progress[i].take() else {
                continue;
            };
            let Some(node) = self.nodes.get(id.as_str()) else {
                if crate::menu::log_enabled() {
                    eprintln!(
                        "[advancements] server informed client about progress for unknown advancement {id}"
                    );
                }
                continue;
            };
            let mut p = Progress::new(criteria);
            p.update(&node.requirements);
            let done = p.is_done();
            self.progress.insert(node.id.clone(), p);
            if !packet.reset
                && done
                && packet.show_advancements
                && let Some(d) = node.display.as_ref().filter(|d| d.show_toast)
            {
                toasts.push(d.clone());
            }
        }
        toasts
    }

    /// `AdvancementTree.remove`: the node and everything under it.
    fn remove(&mut self, id: &str) {
        let Some(node) = self.nodes.remove(id) else {
            return;
        };
        self.order.retain(|o| &**o != id);
        for child in &node.children {
            self.remove(child);
        }
    }

    /// `AdvancementTree.addAll`: each pass inserts those whose parent is there, in
    /// order, until a pass inserts none.
    fn add_all(&mut self, mut pending: Vec<Node>) {
        while !pending.is_empty() {
            let before = pending.len();
            let mut left = Vec::new();
            for node in pending {
                if let Some(node) = self.try_insert(node) {
                    left.push(node);
                }
            }
            if left.len() == before {
                if crate::menu::log_enabled() {
                    let ids: Vec<&str> = left.iter().map(|n| &*n.id).collect();
                    eprintln!("[advancements] couldn't load advancements: {ids:?}");
                }
                break;
            }
            pending = left;
        }
        if crate::menu::log_enabled() {
            eprintln!("[advancements] loaded {} advancements", self.nodes.len());
        }
    }

    /// `tryInsert`: the node back if its parent isn't in the tree yet.
    fn try_insert(&mut self, node: Node) -> Option<Node> {
        if let Some(parent) = &node.parent {
            let Some(p) = self.nodes.get_mut(parent) else {
                return Some(node);
            };
            p.children.push(node.id.clone());
        }
        // (A linked map's `put` keeps a key where it was.)
        if !self.nodes.contains_key(&node.id) {
            self.order.push(node.id.clone());
        }
        self.nodes.insert(node.id.clone(), node);
        None
    }

    /// What the screen reads, as things are now.
    pub fn view(&self) -> AdvancementsView {
        AdvancementsView {
            generation: self.generation,
            resets: self.resets,
            nodes: self
                .order
                .iter()
                .filter_map(|id| self.nodes.get(id).cloned())
                .collect(),
            progress: self
                .progress
                .iter()
                .map(|(id, p)| (id.clone(), ProgressView::from(p)))
                .collect(),
        }
    }
}

/// `String.hashCode`.
fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

/// `Identifier.hashCode` of a full id (`namespace:path`).
pub fn identifier_hash(id: &str) -> i32 {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    java_string_hash(namespace)
        .wrapping_mul(31)
        .wrapping_add(java_string_hash(path))
}

/// The order a `java.util.HashMap` made by `ByteBufCodecs.map(HashMap::new, ...)` (sized
/// for the count, then filled in this order) iterates these identifiers in: by bucket,
/// then as they came. (A bucket of eight or more turns into a tree, whose order differs:
/// not followed.)
pub fn java_hash_map_order<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let hashes: Vec<i32> = ids.map(identifier_hash).collect();
    let n = hashes.len();
    // `tableSizeFor(n)`, then a doubling each time the size passes three quarters.
    let mut cap = n.max(1).next_power_of_two();
    while n > cap * 3 / 4 {
        cap *= 2;
    }
    let bucket = |h: i32| ((h ^ ((h as u32) >> 16) as i32) as u32 as usize) & (cap - 1);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| bucket(hashes[i]));
    order
}

#[cfg(test)]
mod tests {
    use ruthenium_protocol::advancement::{Advancement, DisplayInfo, PositionedAdvancement};

    use super::*;

    /// `AdvancementBytes.java`: a vanilla `HashMap<Identifier, _>` of these ids, made with
    /// their count, iterates them in this order.
    #[test]
    fn progress_is_taken_in_a_java_hash_maps_order() {
        let ids = [
            "minecraft:story/root",
            "minecraft:story/mine_stone",
            "minecraft:nether/root",
            "minecraft:end/root",
            "minecraft:adventure/root",
            "minecraft:husbandry/root",
            "minecraft:story/smelt_iron",
            "custom:x",
        ];
        assert_eq!(
            java_hash_map_order(ids.iter().copied()),
            [6, 1, 5, 4, 2, 3, 7, 0]
        );
    }

    fn display(show_toast: bool) -> DisplayInfo {
        DisplayInfo {
            title: Tag::String("t".into()),
            description: Tag::String("d".into()),
            icon: ItemStack::default(),
            frame: AdvancementType::Task,
            background: None,
            show_toast,
            hidden: false,
        }
    }

    fn adv(
        id: &str,
        parent: Option<&str>,
        toast: Option<bool>,
        req: &[&[&str]],
    ) -> PositionedAdvancement {
        PositionedAdvancement {
            advancement: Advancement {
                id: id.into(),
                parent: parent.map(Into::into),
                display: toast.map(display),
                requirements: req
                    .iter()
                    .map(|s| s.iter().map(|c| (*c).to_owned()).collect())
                    .collect(),
                sends_telemetry_event: false,
            },
            x: 1.5,
            y: 2.0,
        }
    }

    fn done(id: &str, criteria: &[(&str, bool)]) -> (String, CriteriaProgress) {
        (
            id.into(),
            criteria
                .iter()
                .map(|(c, d)| ((*c).to_owned(), d.then_some(1_700_000_000_000)))
                .collect(),
        )
    }

    fn ids(c: &ClientAdvancements) -> Vec<String> {
        c.view().nodes.iter().map(|n| n.id.to_string()).collect()
    }

    /// `addAll`'s passes: a child sent before its parent waits for the next pass; one
    /// whose parent never comes is left out. Removing a node takes its subtree.
    #[test]
    fn the_tree_inserts_in_passes_and_removes_subtrees() {
        let mut c = ClientAdvancements::default();
        let packet = UpdateAdvancements {
            reset: true,
            added: vec![
                adv("m:c", Some("m:b"), Some(true), &[&["x"]]),
                adv("m:b", Some("m:a"), Some(true), &[&["x"]]),
                adv("m:a", None, Some(true), &[&["x"]]),
                adv("m:d", Some("m:a"), None, &[&["x"]]),
                adv("m:orphan", Some("m:none"), Some(true), &[&["x"]]),
            ],
            ..Default::default()
        };
        c.update(packet, |_| Stack::empty());
        // Pass 1: a (then d, whose parent a is now in); pass 2: b; pass 3: c.
        assert_eq!(ids(&c), ["m:a", "m:d", "m:b", "m:c"]);
        assert_eq!(
            (c.get("m:b").unwrap().x, c.get("m:b").unwrap().y),
            (1.5, 2.0)
        );
        let v = c.view();
        assert_eq!(&*v.root_of(v.node("m:c").unwrap()).id, "m:a");
        c.update(
            UpdateAdvancements {
                removed: vec!["m:b".into()],
                ..Default::default()
            },
            |_| Stack::empty(),
        );
        assert_eq!(ids(&c), ["m:a", "m:d"]);
    }

    /// `AdvancementProgress`: percent and text over the requirements (an OR list counts
    /// once), done only when every list has one; a toast only for a done one that shows
    /// toasts, in a packet that isn't a reset and shows advancements.
    #[test]
    fn progress_counts_requirements_and_toasts_follow_the_flags() {
        let mut c = ClientAdvancements::default();
        let tree = UpdateAdvancements {
            reset: true,
            added: vec![
                adv("m:a", None, Some(true), &[&["x", "y"], &["z"]]),
                adv("m:quiet", Some("m:a"), Some(false), &[&["q"]]),
                adv("m:hidden", Some("m:a"), None, &[&["q"]]),
            ],
            progress: vec![done("m:a", &[("x", true)]), done("m:quiet", &[("q", true)])],
            show_advancements: true,
            ..Default::default()
        };
        // A reset shows no toasts, whatever is done.
        assert!(c.update(tree, |_| Stack::empty()).is_empty());
        let v = c.view();
        let a = v.progress["m:a"];
        assert_eq!((a.percent, a.done, a.text), (0.5, false, Some((1, 2))));
        assert!(v.progress["m:quiet"].done);
        // One requirement: no text.
        assert_eq!(v.progress["m:quiet"].text, None);
        let more = |show| UpdateAdvancements {
            progress: vec![
                done("m:a", &[("y", true), ("z", true), ("stale", true)]),
                done("m:quiet", &[("q", true)]),
                done("m:hidden", &[("q", true)]),
                done("m:unknown", &[("q", true)]),
            ],
            show_advancements: show,
            ..Default::default()
        };
        let toasts = c.update(more(true), |_| Stack::empty());
        assert_eq!(toasts.len(), 1, "only m:a shows a toast");
        assert!(c.view().progress["m:a"].done);
        assert!(c.update(more(false), |_| Stack::empty()).is_empty());
        // Not done (one list left): no toast.
        let half = UpdateAdvancements {
            progress: vec![done("m:a", &[("x", true)])],
            show_advancements: true,
            ..Default::default()
        };
        assert!(c.update(half, |_| Stack::empty()).is_empty());
        // No criteria at all: 0 and no text; no requirements: never done.
        let mut p = Progress::new(Vec::new());
        assert_eq!((p.percent(), p.text(), p.is_done()), (0.0, None, false));
        p.update(&Arc::from(Vec::new()));
        assert!(!p.is_done());
    }
}
