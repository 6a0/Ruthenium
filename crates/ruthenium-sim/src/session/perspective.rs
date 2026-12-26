//! What a frame says of the view F5 chose ([`crate::perspective`]): how far the camera
//! entity's detached camera would stand, and the local player as an entity to draw while
//! the camera is out of its eyes, with the name over its head.

use super::*;
use crate::perspective;
use crate::scoreboard::{NameRecord, NameText, Scoreboard};

/// The local player's name as last put together ([`own_name`]), and what from: the
/// teams' and the scoreboard's revisions.
pub(super) type OwnName = Option<([u64; 2], Arc<NameText>)>;

/// How far a detached camera would stand from the camera entity's eyes
/// ([`perspective::camera_distance`]): the spectated entity's (`camera`), or the
/// player's, each with the living entity it rides.
pub(super) fn distance(w: &World, camera: Option<i32>) -> f32 {
    let (own, vehicle) = match camera.and_then(|id| w.entities.get(id)) {
        Some(e) => (
            perspective::entity_distance(e).unwrap_or((1.0, perspective::DEFAULT_DISTANCE)),
            e.vehicle,
        ),
        None => {
            let p = &w.player;
            let distance = p.attributes.camera_distance.value() as f32;
            ((p.scale(), distance), p.riding.as_ref().map(|r| r.vehicle))
        }
    };
    let mount = vehicle
        .and_then(|id| w.entities.get(id))
        .and_then(perspective::entity_distance);
    perspective::camera_distance(own, mount)
}

/// The name over the local player's head as another player's is put together
/// (`Entities::refresh_names`: its team's prefix, colour and suffix about it, the score
/// below it), the same one for as long as nothing of it changes. Vanilla never shows it
/// (the camera's own entity has no name: `LivingEntityRenderer.java:224`); the Nametags
/// module can. It is seen from the game's 64 blocks (the player's own `name_tag_distance`
/// isn't kept) and hidden through walls while sneaking.
pub(super) fn own_name(
    cache: &mut OwnName,
    name: &str,
    teams: &Teams,
    scores: &Scoreboard,
    discrete: bool,
) -> NameRecord {
    let stamp = [teams.rev(), scores.rev()];
    let text = match cache.as_ref() {
        Some((s, text)) if *s == stamp => text.clone(),
        _ => {
            let own = Tag::String(name.to_owned());
            let shown = match teams.team_of(name) {
                Some(t) => crate::scoreboard::team_name(&t.prefix, own, &t.suffix, t.colour),
                None => own,
            };
            let text = NameText {
                name: shown,
                below: scores.below_name(name),
            };
            let text = match cache.take() {
                Some((_, old)) if *old == text => old,
                _ => Arc::new(text),
            };
            *cache = Some((stamp, text.clone()));
            text
        }
    };
    NameRecord {
        text,
        discrete,
        distance: 64.0,
        below_distance: 10.0,
        offset: if name == "deadmau5" { -10 } else { 0 },
    }
}

/// The colour of the local player's Glowing outline, as another entity's
/// (`shouldEntityAppearGlowing`: glowing, or a spectator's Highlight Players), in its
/// team's colour or white.
pub(super) fn own_outline(
    p: &LocalPlayer,
    teams: &Teams,
    name: &str,
    highlight: bool,
) -> Option<u32> {
    if p.data.flags & crate::player::flag::GLOWING == 0 && !highlight {
        return None;
    }
    let named = (teams.team_of(name).and_then(|t| t.colour))
        .and_then(|c| usize::try_from(c).ok())
        .and_then(|c| ruthenium_protocol::text::NAMED_COLORS.get(c));
    Some(named.map_or(0xFF_FFFF, |c| c.1))
}

/// The local player as an entity to draw (`LevelExtractor.extractVisibleEntities` draws
/// it while it is the camera's entity and the camera is detached).
pub(super) fn own_record(
    p: &LocalPlayer,
    uuid: u128,
    avatar: Option<Box<crate::avatar::AvatarRecord>>,
    name: Option<NameRecord>,
    outline: Option<u32>,
) -> EntityRecord {
    let d = p.dimensions();
    EntityRecord {
        id: p.entity_id,
        uuid,
        entity_type: ruthenium_data::v26_3::registries::EntityType::Player.id() as i32,
        position: p.position,
        old_position: p.old_position,
        y_rot: p.y_rot,
        x_rot: p.x_rot,
        old_rot: p.old_rot,
        on_ground: p.on_ground,
        pose: p.pose.id(),
        baby: false,
        age: p.tick_count(),
        size: [d.width, d.height],
        eye_height: d.eye_height,
        flags: p.shown_flags(),
        vehicle: p.riding.as_ref().map(|r| r.vehicle),
        look: None,
        mob: None,
        avatar,
        name,
        outline,
        leash: None,
    }
}
