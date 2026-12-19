//! The faces of end portals and end gateways, as blocks (`TheEndPortalRenderer`,
//! `TheEndGatewayRenderer`) and as what items and block displays show of them
//! (`EndCubeSpecialRenderer`): model_portal.frag draws the End's sky and the stars over it.
//! (A gateway's beam is not drawn.)

use super::*;

/// The stars, and the sky behind them (`AbstractEndPortalRenderer`), below
/// `textures/entity`.
pub(super) const STARS: &str = "end_portal/end_portal";
pub(super) const SKY: &str = "../environment/end_sky";
/// In a part's colour, beside the sky's number: it is a gateway's.
const GATEWAY: u32 = 1 << 31;
/// How far away a gateway is drawn (`TheEndGatewayRenderer.getViewDistance`).
const GATEWAY_DISTANCE: f64 = 256.0;
const DAY: i64 = 24_000;

/// One end portal or end gateway of a section.
#[derive(Clone, Copy)]
pub(super) struct CachedEnd {
    pub(super) pos: [i32; 3],
    pub(super) kind: Kind,
    pub(super) state: u32,
}

/// How far away a block's block entity is drawn, squared.
pub(super) fn reach_sq(kind: Option<Kind>) -> f64 {
    match kind {
        Some(Kind::EndGateway) => GATEWAY_DISTANCE * GATEWAY_DISTANCE,
        _ => VIEW_DISTANCE * VIEW_DISTANCE,
    }
}

/// Whether one of a section's block entities is drawn from farther than the others are,
/// and how far then, squared.
pub(crate) fn reaches_far(list: &SectionEntities) -> bool {
    (list.iter()).any(|&(_, state)| Kind::of(u32::from(state)) == Some(Kind::EndGateway))
}

/// [`GATEWAY_DISTANCE`] squared, for [`reaches_far`].
pub(crate) const FAR_SQ: f64 = GATEWAY_DISTANCE * GATEWAY_DISTANCE;

/// The share of a day that has passed (`GlobalSettingsUniform`'s `GameTime`), in 24 bits.
fn day_share(game_time: i64, partial: f32) -> u32 {
    let ticks = game_time.rem_euclid(DAY) as f64 + f64::from(partial);
    ((ticks / DAY as f64).rem_euclid(1.0) * f64::from(1 << 24)) as u32 & 0xFF_FFFF
}

impl BlockEntityRenderer {
    /// The level's time, which the stars in end portals move by.
    pub fn portal_set_time(&mut self, game_time: i64, partial: f32) {
        self.portal_time = day_share(game_time, partial);
    }

    /// Adds an end portal's or a gateway's block; `origin` is its corner, from the camera.
    pub(super) fn add_end_block(
        &mut self,
        kind: Kind,
        state: u32,
        origin: [f32; 3],
        textures: &TextureTable,
    ) {
        let placed = Affine::IDENTITY
            .translate(origin)
            .then_inner(place::transform(kind, state));
        match kind {
            // Only its top and its bottom (`TheEndPortalBlockEntity.shouldRenderFace`).
            Kind::EndPortal => self.add_end_faces(EndCubeEffect::Portal, placed, true, textures),
            // (Its neighbours hide those of a gateway's faces that the game leaves out.)
            Kind::EndGateway => self.add_end_faces(EndCubeEffect::Gateway, placed, false, textures),
            _ => {}
        }
    }

    /// Adds the cube at `placed`, or only its bottom and its top.
    pub(super) fn add_end_faces(
        &mut self,
        effect: EndCubeEffect,
        placed: Affine,
        flat: bool,
        textures: &TextureTable,
    ) {
        let stars = self.mob_texture(STARS, textures);
        let (Some(stars), Some(sky)) = (stars, self.mob_texture(SKY, textures)) else {
            return;
        };
        let gateway = match effect {
            EndCubeEffect::Portal => 0,
            EndCubeEffect::Gateway => GATEWAY,
        };
        self.parts.clear();
        self.models
            .draw(Model::EndCube, Pose::Rest, &mut self.parts);
        for p in &self.parts {
            self.instances.push(Instance {
                // (The place tells the two apart: what is drawn together has as many quads.)
                batch: (PORTAL, u32::from(flat), p.first_quad),
                quads: if flat { 2 } else { p.quads },
                transform: placed.then_inner(p.transform),
                light: entities::UNSHADED | record_light(15, 15),
                colour: sky.index() | gateway,
                texture: stars,
                hurt: false,
                glint: Glint::bits(self.portal_time),
                source: 0,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> u32 {
        use ruthenium_data::v26_3::blocks::{BlockState, STATE_COUNT};
        (0..STATE_COUNT as u32)
            .find(|&id| BlockState::from_id(id).unwrap().block().name() == name)
            .unwrap()
    }

    #[test]
    fn the_stars_move_with_the_levels_day() {
        assert_eq!(day_share(0, 0.0), 0);
        assert_eq!(day_share(12_000, 0.0), 1 << 23);
        assert_eq!(day_share(24_000 * 5 + 6_000, 0.0), 1 << 22);
        // The last tick's end is the next day's start, not past the 24 bits.
        assert_eq!(day_share(23_999, 1.0), 0);
        // A frame moves them, not only a tick.
        assert!(day_share(100, 0.5) > day_share(100, 0.25));
        // What a part says of it comes back whole.
        assert_eq!(
            Glint::bits(day_share(23_999, 0.9)).scroll_bits(),
            Some(day_share(23_999, 0.9))
        );
    }

    #[test]
    fn gateways_are_seen_from_afar() {
        let gateway = state("minecraft:end_gateway");
        let chest = state("minecraft:chest");
        assert_eq!(reach_sq(Kind::of(gateway)), 256.0 * 256.0);
        assert_eq!(
            reach_sq(Kind::of(state("minecraft:end_portal"))),
            64.0 * 64.0
        );
        assert_eq!(reach_sq(Kind::of(chest)), 64.0 * 64.0);
        let list = |s: u32| [([0u8; 3], s as u16)];
        assert!(reaches_far(&list(gateway)));
        assert!(!reaches_far(&list(chest)));
    }
}
