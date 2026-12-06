//! Maps as the server sends them (`ClientboundMapItemDataPacket`): a map's scale and
//! lock, its decorations and a patch of its colours.

use ruthenium_data::v26_3::registries::MapDecorationType;

use crate::nbt::Tag;
use crate::wire::{Reader, WireError};

/// `ClientboundMapItemDataPacket`.
#[derive(Debug, Clone, PartialEq)]
pub struct MapItemData {
    /// `MapId`.
    pub map_id: i32,
    /// The map's scale and whether it is locked: the client takes them only when it
    /// first hears of the map (`handleMapItemData`, `MapItemSavedData.createForClient`).
    pub scale: i8,
    pub locked: bool,
    /// Every decoration the map shows now, when they changed since the last packet.
    pub decorations: Option<Vec<MapDecoration>>,
    /// Colours that changed, if any did.
    pub patch: Option<MapPatch>,
}

/// `MapDecoration`: a mark on a map.
#[derive(Debug, Clone, PartialEq)]
pub struct MapDecoration {
    /// Its type (`MapDecorationType`, a built-in registry: an id it lacks is refused,
    /// as `byIdOrThrow` refuses it).
    pub kind: MapDecorationType,
    /// Where it is, in half map pixels from the map's centre.
    pub x: i8,
    pub y: i8,
    /// Which way it points, in sixteenths of a turn (0 to 15: the record keeps the low
    /// four bits).
    pub rot: u8,
    /// A banner's name.
    pub name: Option<Tag>,
}

/// `MapItemSavedData.MapPatch`: a rectangle of colours, rows first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPatch {
    pub start_x: u8,
    pub start_y: u8,
    pub width: u8,
    pub height: u8,
    /// Packed colours (`MapColor` id times four plus brightness), `x + y * width`.
    pub colours: Vec<u8>,
}

impl MapItemData {
    /// `ClientboundMapItemDataPacket.STREAM_CODEC`.
    pub fn read(r: &mut Reader<'_>) -> Result<MapItemData, WireError> {
        let map_id = r.varint()?;
        let scale = r.u8()? as i8;
        let locked = r.bool()?;
        let decorations = if r.bool()? {
            let n = r.count(usize::MAX)?;
            let mut list = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                list.push(MapDecoration::read(r)?);
            }
            Some(list)
        } else {
            None
        };
        Ok(MapItemData {
            map_id,
            scale,
            locked,
            decorations,
            patch: MapPatch::read(r)?,
        })
    }
}

impl MapDecoration {
    fn read(r: &mut Reader<'_>) -> Result<MapDecoration, WireError> {
        let kind = u32::try_from(r.varint()?)
            .ok()
            .and_then(MapDecorationType::from_id)
            .ok_or(WireError::Invalid("map decoration type"))?;
        let x = r.u8()? as i8;
        let y = r.u8()? as i8;
        let rot = r.u8()? & 15;
        // `ComponentSerialization.OPTIONAL_STREAM_CODEC`.
        let name = if r.bool()? {
            Some(r.nbt()?.ok_or(WireError::Invalid("text component"))?)
        } else {
            None
        };
        Ok(MapDecoration {
            kind,
            x,
            y,
            rot,
            name,
        })
    }
}

impl MapPatch {
    /// `MapPatch.read`: a width of 0 stands for no patch.
    fn read(r: &mut Reader<'_>) -> Result<Option<MapPatch>, WireError> {
        let width = r.u8()?;
        if width == 0 {
            return Ok(None);
        }
        let height = r.u8()?;
        let start_x = r.u8()?;
        let start_y = r.u8()?;
        // (`FriendlyByteBuf.readByteArray`: at most what is left.)
        let colours = r.byte_array(r.remaining())?.to_vec();
        Ok(Some(MapPatch {
            start_x,
            start_y,
            width,
            height,
            colours,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn read(bytes: &[u8]) -> MapItemData {
        let mut r = Reader::new(bytes);
        let p = MapItemData::read(&mut r).unwrap();
        r.finish().unwrap();
        p
    }

    /// Bytes 26.3's own codec wrote (`MapGolden`): a map with three decorations (a
    /// player, a named banner at the corner, a frame whose rotation 20 the record cut to
    /// 4) and a patch of six colours; one with an empty list of decorations and no patch.
    #[test]
    fn reads_what_vanilla_writes() {
        let p = read(&hex(
            "ac020301010300fb0c0700187f80080108000442617365010000040003020a14060102030405f6",
        ));
        assert_eq!((p.map_id, p.scale, p.locked), (300, 3, true));
        let d = p.decorations.unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(
            (d[0].kind, d[0].x, d[0].y, d[0].rot, &d[0].name),
            (MapDecorationType::Player, -5, 12, 7, &None)
        );
        assert_eq!(
            (d[1].kind, d[1].x, d[1].y, d[1].rot),
            (MapDecorationType::BannerRed, 127, -128, 8)
        );
        assert_eq!(d[1].name, Some(Tag::String("Base".into())));
        assert_eq!((d[2].kind, d[2].rot), (MapDecorationType::Frame, 4));
        assert_eq!(
            p.patch,
            Some(MapPatch {
                start_x: 10,
                start_y: 20,
                width: 3,
                height: 2,
                colours: vec![1, 2, 3, 4, 5, 0xF6],
            })
        );
        let p = read(&hex("070400010000"));
        assert_eq!((p.map_id, p.scale, p.locked), (7, 4, false));
        assert_eq!(p.decorations, Some(Vec::new()));
        assert_eq!(p.patch, None);
    }

    /// A packet a vanilla 26.3 server sent (a flat world): map 0's player, two item frames
    /// (turned a half and three quarters), three decorations of the item's own at 30, 60
    /// and 135 degrees, and a banner named "Base".
    #[test]
    fn reads_a_servers_packet() {
        let p = read(&hex(
            "000000010700010100000106040800010c000c00041428010008d90a03001a3cc506001801030801\
             0800044261736500",
        ));
        assert_eq!((p.map_id, p.scale, p.locked, p.patch), (0, 0, false, None));
        let d: Vec<_> = (p.decorations.unwrap().into_iter())
            .map(|d| (d.kind, d.x, d.y, d.rot, d.name))
            .collect();
        use MapDecorationType as T;
        assert_eq!(
            d,
            [
                (T::Player, 1, 1, 0, None),
                (T::Frame, 6, 4, 8, None),
                (T::Frame, 12, 0, 12, None),
                (T::TargetX, 20, 40, 1, None),
                (T::Mansion, -39, 10, 3, None),
                (T::RedX, 60, -59, 6, None),
                (T::BannerRed, 1, 3, 8, Some(Tag::String("Base".into()))),
            ]
        );
    }

    /// A whole map's colours: the patch's array is as long as it says (16384, a
    /// three-byte VarInt); a rotation byte above 15 keeps its low bits.
    #[test]
    fn reads_a_whole_map_and_cuts_rotations() {
        let mut b = vec![0, 0, 0, 0, 128, 128, 0, 0, 0x80, 0x80, 1];
        b.extend((0..16384u32).map(|i| (i * 7 + (i >> 7)) as u8));
        let p = read(&b);
        let patch = p.patch.unwrap();
        assert_eq!(
            (patch.width, patch.height, patch.colours.len()),
            (128, 128, 16384)
        );
        assert_eq!(patch.colours[129], (129 * 7 + 1) as u8);
        assert_eq!(p.decorations, None);
        // A rotation of 0xF3 (as a signed byte, -13): 3.
        let p = read(&[1, 0, 0, 1, 1, 2, 0, 0, 0xF3, 0, 0]);
        assert_eq!(p.decorations.unwrap()[0].rot, 3);
        // A type the registry lacks is refused, as is a patch longer than the packet.
        let mut r = Reader::new(&[1, 0, 0, 1, 1, 40, 0, 0, 0, 0, 0]);
        assert!(MapItemData::read(&mut r).is_err());
        let mut r = Reader::new(&[1, 0, 0, 0, 1, 1, 0, 0, 5, 1]);
        assert!(MapItemData::read(&mut r).is_err());
    }
}
