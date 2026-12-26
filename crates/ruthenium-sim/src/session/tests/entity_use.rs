//! The use key on an entity, through the session: what goes to the server and what the
//! click leaves behind.

use super::*;
use crate::inventory::Hand;
use ruthenium_data::v26_3::packets::play as pl;
use ruthenium_data::v26_3::registries::{EntityType, Item};
use ruthenium_protocol::item::{ComponentPatch, ItemStack};

const ID: i32 = 900;

/// What a click that passes sends: the item's own use, then the click of the other hand.
const PASSED: [&str; 3] = ["interact", "use item", "interact"];

/// An entity two blocks before the player's eyes, and an item in the hand.
fn facing(kind: EntityType, item: Item) -> Option<Rig> {
    let mut r = start(Some(physics()?));
    r.game.phase = Phase::Play;
    r.frame(50);
    let p = &mut r.game.world.as_mut().unwrap().player;
    p.set_game_type(play::SURVIVAL);
    (p.y_rot, p.x_rot) = (0.0, 45.0);
    let [x, y, z] = p.position;
    r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
        entity_id: ID,
        uuid: 900,
        entity_type: kind.id() as i32,
        position: [x, y, z + 1.6],
        movement: [0.0; 3],
        x_rot: 0,
        y_rot: 0,
        y_head_rot: 0,
        data: 0,
    })));
    r.packet(play::Clientbound::SetPlayerInventory {
        slot: 0,
        item: ItemStack {
            item: item.id() as i32,
            count: 1,
            patch: ComponentPatch::default(),
        },
    });
    r.frame(50);
    Some(r)
}

/// A press of the use key: the interact and use packets it sent, in order.
fn press(r: &mut Rig) -> Vec<&'static str> {
    r.game.world.as_mut().unwrap().game_mode.right_click_delay = 0;
    let _ = r.remote.sent();
    r.frame_with(
        50,
        FrameInput {
            use_clicks: 1,
            ..FrameInput::default()
        },
    );
    (r.remote.sent().into_iter())
        .filter_map(|s| match s {
            Sent::Packet(p) if p[0] == pl::Serverbound::Interact.id() as u8 => Some("interact"),
            Sent::Packet(p) if p[0] == pl::Serverbound::UseItem.id() as u8 => Some("use item"),
            _ => None,
        })
        .collect()
}

fn held(r: &Rig) -> String {
    let p = &r.game.world.as_ref().unwrap().player;
    p.hand(Hand::Main).describe()
}

/// A cow is milked with the one packet; what a zombie doesn't take is used on its own.
#[test]
fn a_taken_click_sends_no_use_of_the_item() {
    let Some(mut r) = facing(EntityType::Cow, Item::Bucket) else {
        return;
    };
    assert_eq!(press(&mut r), ["interact"]);
    assert_eq!(held(&r), "minecraft:milk_bucket*1");
    let mut r = facing(EntityType::Zombie, Item::Bucket).unwrap();
    assert_eq!(press(&mut r), PASSED);
}

/// The player's own wolf sits by its owner's UUID, as the server names the player.
#[test]
fn the_players_own_wolf_takes_the_click() {
    let Some(mut r) = facing(EntityType::Wolf, Item::Stick) else {
        return;
    };
    let field = |r: &Rig, name: &str| {
        let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR").unwrap());
        let path = game
            .join("versions/26.3/exports")
            .join(ruthenium_prepare::exporters::ENTITY_DIMENSIONS);
        let types =
            ruthenium_prepare::exporters::read_entity_types(&std::fs::read(path).unwrap()).unwrap();
        let wolf = r.game.world.as_ref().unwrap().entities.get(ID).unwrap();
        (types
            .iter()
            .find(|d| d.id as i32 == wolf.entity_type)
            .unwrap())
        .field(name)
        .unwrap()
    };
    let flags = field(&r, "TamableAnimal.DATA_FLAGS_ID");
    let owner = field(&r, "TamableAnimal.DATA_OWNERUUID_ID");
    r.game.uuid = 4321;
    for (whose, sent) in [(4322, PASSED.to_vec()), (4321, vec!["interact"])] {
        r.packet(play::Clientbound::SetEntityData {
            entity_id: ID,
            complete: true,
            values: vec![
                (flags, play::DataValue::Byte(4)),
                (owner, play::DataValue::OptionalEntity(Some(whose))),
            ],
        });
        r.frame(50);
        assert_eq!(press(&mut r), sent, "{whose}");
    }
}

/// The leash packet reaches the entity: its holder's click undoes it. A scooped fish is
/// gone at once.
#[test]
fn leashes_and_scooped_fish() {
    let Some(mut r) = facing(EntityType::Zombie, Item::Stick) else {
        return;
    };
    assert_eq!(press(&mut r), PASSED);
    let holder = r.game.world.as_ref().unwrap().player.entity_id;
    let link = |holder| play::Clientbound::SetEntityLink {
        entity_id: ID,
        holder,
    };
    r.packet(link(holder));
    r.frame(50);
    assert_eq!(press(&mut r), ["interact"]);
    r.packet(link(0));
    r.frame(50);
    assert_eq!(press(&mut r), PASSED);
    let mut r = facing(EntityType::Salmon, Item::WaterBucket).unwrap();
    assert_eq!(press(&mut r), ["interact"]);
    assert_eq!(held(&r), "minecraft:salmon_bucket*1");
    assert!(r.game.world.as_ref().unwrap().entities.get(ID).is_none());
}
