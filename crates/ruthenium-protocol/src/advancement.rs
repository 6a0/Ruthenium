//! The advancements' packets (`ClientboundUpdateAdvancementsPacket`,
//! `ClientboundSelectAdvancementsTabPacket`, `ServerboundSeenAdvancementsPacket`) and what
//! they carry: an advancement as the client gets it (`Advancement.STREAM_CODEC`: its
//! parent, its `DisplayInfo`, its requirements; no criteria or rewards), and each one's
//! progress (`AdvancementProgress.STREAM_CODEC`: its criteria and when each was done).

use crate::item::ItemStack;
use crate::nbt::Tag;
use crate::wire::{Reader, WireError};

/// `AdvancementType`: how an advancement is framed and announced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AdvancementType {
    #[default]
    Task,
    Challenge,
    Goal,
}

impl AdvancementType {
    /// `AdvancementType.STREAM_CODEC`: by id, an unknown one read as `TASK`
    /// (`ByIdMap.OutOfBoundsStrategy.ZERO`, AdvancementType.java:15).
    pub fn by_id(id: i32) -> AdvancementType {
        match id {
            1 => AdvancementType::Challenge,
            2 => AdvancementType::Goal,
            _ => AdvancementType::Task,
        }
    }

    /// `getSerializedName`: `advancements.toast.<name>` names it in a toast.
    pub fn name(self) -> &'static str {
        match self {
            AdvancementType::Task => "task",
            AdvancementType::Challenge => "challenge",
            AdvancementType::Goal => "goal",
        }
    }

    /// `getChatColor`: green, but dark purple for a challenge.
    pub fn chat_colour(self) -> &'static str {
        match self {
            AdvancementType::Challenge => "dark_purple",
            _ => "green",
        }
    }
}

/// `DisplayInfo` as the network carries it (`DisplayInfo.fromNetwork`): no
/// `announce_to_chat`, which the client never gets.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    pub title: Tag,
    pub description: Tag,
    /// `ItemStackTemplate`.
    pub icon: ItemStack,
    pub frame: AdvancementType,
    /// The tab's background (`ClientAsset.ResourceTexture`'s id, as `minecraft:gui/...`);
    /// only a root has one.
    pub background: Option<String>,
    pub show_toast: bool,
    pub hidden: bool,
}

impl DisplayInfo {
    /// `DisplayInfo.fromNetwork`: the title and description (`TRUSTED_STREAM_CODEC`), the
    /// icon, the frame, an int of flags (1 a background follows, 2 shows a toast, 4
    /// hidden), then the background's id.
    pub fn read(r: &mut Reader<'_>) -> Result<DisplayInfo, WireError> {
        let title = text(r)?;
        let description = text(r)?;
        let icon = ItemStack::read_template(r)?;
        let frame = AdvancementType::by_id(r.varint()?);
        let flags = r.i32()?;
        let background = if flags & 1 != 0 {
            Some(r.identifier()?)
        } else {
            None
        };
        Ok(DisplayInfo {
            title,
            description,
            icon,
            frame,
            background,
            show_toast: flags & 2 != 0,
            hidden: flags & 4 != 0,
        })
    }
}

/// An `AdvancementHolder` as the network carries it: the id, then `Advancement`'s
/// parent, display, requirements and `sends_telemetry_event`.
#[derive(Debug, Clone, PartialEq)]
pub struct Advancement {
    pub id: String,
    pub parent: Option<String>,
    pub display: Option<DisplayInfo>,
    /// `AdvancementRequirements`: every list needs one of its criteria done.
    pub requirements: Vec<Vec<String>>,
    pub sends_telemetry_event: bool,
}

impl Advancement {
    /// `AdvancementHolder.STREAM_CODEC`.
    pub fn read(r: &mut Reader<'_>) -> Result<Advancement, WireError> {
        let id = r.identifier()?;
        let parent = if r.bool()? {
            Some(r.identifier()?)
        } else {
            None
        };
        let display = if r.bool()? {
            Some(DisplayInfo::read(r)?)
        } else {
            None
        };
        let n = r.count(usize::MAX)?;
        let mut requirements = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            let m = r.count(usize::MAX)?;
            let mut any = Vec::with_capacity(m.min(256));
            for _ in 0..m {
                any.push(r.string(crate::wire::MAX_STRING)?.to_owned());
            }
            requirements.push(any);
        }
        Ok(Advancement {
            id,
            parent,
            display,
            requirements,
            sends_telemetry_event: r.bool()?,
        })
    }
}

/// `ClientboundUpdateAdvancementsPacket.PositionedAdvancement`: an advancement and where
/// the server's `TreeNodePosition` put it in its tab.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedAdvancement {
    pub advancement: Advancement,
    pub x: f32,
    pub y: f32,
}

/// One advancement's progress (`AdvancementProgress`): each criterion, and when it was
/// done in milliseconds since the epoch (`CriterionProgress`, `ByteBufCodecs.INSTANT`),
/// in the packet's order.
pub type CriteriaProgress = Vec<(String, Option<i64>)>;

/// `ClientboundUpdateAdvancementsPacket`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateAdvancements {
    /// `shouldReset`: the tree and the progress start again (the first packet of a
    /// connection, or a reload).
    pub reset: bool,
    pub added: Vec<PositionedAdvancement>,
    pub removed: Vec<String>,
    /// By advancement, in the packet's order (vanilla reads them into a `HashMap`).
    pub progress: Vec<(String, CriteriaProgress)>,
    /// `showAdvancements`: toasts may show (false while the server holds them back).
    pub show_advancements: bool,
}

impl UpdateAdvancements {
    /// `ClientboundUpdateAdvancementsPacket.STREAM_CODEC`.
    pub fn read(r: &mut Reader<'_>) -> Result<UpdateAdvancements, WireError> {
        let reset = r.bool()?;
        let n = r.count(usize::MAX)?;
        let mut added = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let advancement = Advancement::read(r)?;
            let (x, y) = (r.f32()?, r.f32()?);
            added.push(PositionedAdvancement { advancement, x, y });
        }
        let n = r.count(usize::MAX)?;
        let mut removed = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            removed.push(r.identifier()?);
        }
        let n = r.count(usize::MAX)?;
        let mut progress = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let id = r.identifier()?;
            let m = r.count(usize::MAX)?;
            let mut criteria = Vec::with_capacity(m.min(256));
            for _ in 0..m {
                let name = r.string(crate::wire::MAX_STRING)?.to_owned();
                let done = if r.bool()? { Some(r.i64()?) } else { None };
                criteria.push((name, done));
            }
            progress.push((id, criteria));
        }
        Ok(UpdateAdvancements {
            reset,
            added,
            removed,
            progress,
            show_advancements: r.bool()?,
        })
    }
}

/// A text component in its NBT form (`ComponentSerialization.TRUSTED_STREAM_CODEC`).
fn text(r: &mut Reader<'_>) -> Result<Tag, WireError> {
    r.nbt()?.ok_or(WireError::Invalid("text component"))
}

/// `ServerboundSeenAdvancementsPacket.Action`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeenAdvancements {
    /// `OPENED_TAB`: the screen shows this tab (its root's id).
    OpenedTab(String),
    /// `CLOSED_SCREEN`.
    ClosedScreen,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::play;
    use crate::wire::Reader;
    use ruthenium_data::v26_3::packets::play as pl;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// `ClientboundUpdateAdvancementsPacket` as 26.3 writes it (`AdvancementBytes.java`):
    /// a reset adding `story/root` (background, one requirement, telemetry), `custom:a/b`
    /// (a challenge with three diamonds, a toast, hidden, two requirement lists) and a
    /// recipe advancement without display, removing `minecraft:old`, with one criterion
    /// done at 2026-12-09 10:00:00 UTC.
    const UPDATE: &str = "0103146d696e6563726166743a73746f72792f726f6f7400010a0800097472616e736c617465001d616476616e63656d656e74732e73746f72792e726f6f742e7469746c65000a0800097472616e736c6174650023616476616e63656d656e74732e73746f72792e726f6f742e6465736372697074696f6e003601000000000000012c6d696e6563726166743a6775692f616476616e63656d656e74732f6261636b67726f756e64732f73746f6e6501010e6372616674696e675f7461626c6501000000003fc000000a637573746f6d3a612f6201146d696e6563726166743a73746f72792f726f6f74010a080005636f6c6f720004617175610800047465787400055368696e79000800104765742074776f206f66207468657365f407030000010000000602020178017901017a003f80000040100000186d696e6563726166743a726563697065732f6d6973632f7801146d696e6563726166743a73746f72792f726f6f740000000000000000000000010d6d696e6563726166743a6f6c64010a637573746f6d3a612f6201017801000001a25a3ee10001";

    #[test]
    fn reads_vanillas_update_advancements() {
        let b = hex(UPDATE);
        let play::Clientbound::UpdateAdvancements(p) =
            play::Clientbound::decode(pl::Clientbound::UpdateAdvancements.id(), &b).unwrap()
        else {
            panic!("not update_advancements");
        };
        assert!(p.reset && p.show_advancements);
        assert_eq!(p.added.len(), 3);
        let root = &p.added[0];
        assert_eq!(root.advancement.id, "minecraft:story/root");
        assert_eq!(
            (root.advancement.parent.as_deref(), root.x, root.y),
            (None, 0.0, 1.5)
        );
        assert!(root.advancement.sends_telemetry_event);
        assert_eq!(
            root.advancement.requirements,
            [vec!["crafting_table".to_owned()]]
        );
        let d = root.advancement.display.as_ref().unwrap();
        assert_eq!(
            d.background.as_deref(),
            Some("minecraft:gui/advancements/backgrounds/stone")
        );
        assert_eq!(
            (d.frame, d.show_toast, d.hidden),
            (AdvancementType::Task, false, false)
        );
        assert_eq!(d.icon.count, 1);
        let child = &p.added[1];
        assert_eq!(child.advancement.id, "custom:a/b");
        assert_eq!(
            child.advancement.parent.as_deref(),
            Some("minecraft:story/root")
        );
        assert_eq!((child.x, child.y), (1.0, 2.25));
        let d = child.advancement.display.as_ref().unwrap();
        assert_eq!(
            (d.frame, d.show_toast, d.hidden),
            (AdvancementType::Challenge, true, true)
        );
        assert_eq!((d.background.as_deref(), d.icon.count), (None, 3));
        assert_eq!(
            child.advancement.requirements,
            [vec!["x".to_owned(), "y".to_owned()], vec!["z".to_owned()]]
        );
        assert!(p.added[2].advancement.display.is_none());
        assert!(p.added[2].advancement.requirements.is_empty());
        assert_eq!(p.removed, ["minecraft:old"]);
        // 2026-12-09T10:00:00Z.
        assert_eq!(
            p.progress,
            [(
                "custom:a/b".to_owned(),
                vec![("x".to_owned(), Some(1_796_810_400_000))]
            )]
        );
        // Cut short anywhere, it fails rather than reads something else.
        for cut in [1, 40, b.len() / 2, b.len() - 1] {
            assert!(
                play::Clientbound::decode(pl::Clientbound::UpdateAdvancements.id(), &b[..cut])
                    .is_err(),
                "{cut}"
            );
        }
    }

    #[test]
    fn reads_the_tab_packet_and_writes_seen() {
        let decode = |b: &[u8]| {
            play::Clientbound::decode(pl::Clientbound::SelectAdvancementsTab.id(), b).unwrap()
        };
        assert_eq!(
            decode(&hex("01146d696e6563726166743a73746f72792f726f6f74")),
            play::Clientbound::SelectAdvancementsTab {
                tab: Some("minecraft:story/root".into())
            }
        );
        assert_eq!(
            decode(&[0]),
            play::Clientbound::SelectAdvancementsTab { tab: None }
        );
        let body = |p: Vec<u8>| {
            let mut r = Reader::new(&p);
            assert_eq!(
                r.varint().unwrap(),
                pl::Serverbound::SeenAdvancements.id() as i32
            );
            r.rest().to_vec()
        };
        assert_eq!(
            body(play::seen_advancements(&SeenAdvancements::OpenedTab(
                "minecraft:story/root".into()
            ))),
            hex("00146d696e6563726166743a73746f72792f726f6f74")
        );
        assert_eq!(
            body(play::seen_advancements(&SeenAdvancements::ClosedScreen)),
            [1]
        );
        // `ByIdMap.OutOfBoundsStrategy.ZERO`.
        assert_eq!(AdvancementType::by_id(7), AdvancementType::Task);
        assert_eq!(AdvancementType::by_id(2), AdvancementType::Goal);
    }
}
