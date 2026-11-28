//! What an item's tooltip reads of the game's code (`tooltip` v1, `TooltipExporter`):
//! the attributes' and effects' names and kinds, the effects' attribute modifiers, the
//! potions' effects, and the lines an item's own class adds to a plain stack of it.

use super::Reader;

/// An attribute of `BuiltInRegistries.ATTRIBUTE`, in registry order.
#[derive(Debug, Clone, PartialEq)]
pub struct TooltipAttributeData {
    /// e.g. `minecraft:attack_damage`.
    pub key: String,
    /// Its translation key.
    pub description: String,
    /// `Attribute.Sentiment`: 0 more of it is good, 1 neither, 2 more of it is bad.
    pub sentiment: u8,
}

/// A mob effect, in registry order.
#[derive(Debug, Clone, PartialEq)]
pub struct TooltipEffectData {
    pub key: String,
    pub description: String,
    /// `MobEffectCategory`: 0 beneficial, 1 harmful, 2 neutral.
    pub category: u8,
    /// The attributes it changes: the attribute's registry id, the modifier's id, the
    /// amount at amplifier 0 and the operation's id.
    pub modifiers: Vec<(u32, String, f64, u8)>,
}

/// A potion, in registry order.
#[derive(Debug, Clone, PartialEq)]
pub struct TooltipPotionData {
    pub key: String,
    /// Each effect's registry id, its duration in ticks and its amplifier.
    pub effects: Vec<(u32, i32, i32)>,
}

/// The whole export.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TooltipData {
    pub attributes: Vec<TooltipAttributeData>,
    pub effects: Vec<TooltipEffectData>,
    pub potions: Vec<TooltipPotionData>,
    /// By item registry id: the lines its class adds (`Item.appendHoverText`), each a
    /// text component as network NBT.
    pub item_lines: Vec<Vec<Vec<u8>>>,
    /// The dye colours by id: name, and the colour a firework star of it has.
    pub dyes: Vec<(String, u32)>,
}

pub fn read_tooltip_data(bytes: &[u8]) -> Result<TooltipData, String> {
    let mut r = Reader::open(bytes, "tooltip", 1)?;
    let n = r.u32()?;
    let mut attributes = Vec::with_capacity(n.min(1024) as usize);
    for _ in 0..n {
        attributes.push(TooltipAttributeData {
            key: r.string()?,
            description: r.string()?,
            sentiment: r.u8()?,
        });
    }
    let n = r.u32()?;
    let mut effects = Vec::with_capacity(n.min(1024) as usize);
    for _ in 0..n {
        let (key, description, category) = (r.string()?, r.string()?, r.u8()?);
        let count = r.u32()?;
        let mut modifiers = Vec::with_capacity(count.min(64) as usize);
        for _ in 0..count {
            modifiers.push((r.u32()?, r.string()?, r.f64()?, r.u8()?));
        }
        effects.push(TooltipEffectData {
            key,
            description,
            category,
            modifiers,
        });
    }
    let n = r.u32()?;
    let mut potions = Vec::with_capacity(n.min(1024) as usize);
    for _ in 0..n {
        let key = r.string()?;
        let count = r.u32()?;
        let mut effects = Vec::with_capacity(count.min(64) as usize);
        for _ in 0..count {
            effects.push((r.u32()?, r.u32()? as i32, r.u32()? as i32));
        }
        potions.push(TooltipPotionData { key, effects });
    }
    let n = r.u32()?;
    let mut item_lines = Vec::with_capacity(n.min(1 << 16) as usize);
    for _ in 0..n {
        let count = r.u32()?;
        let mut lines = Vec::with_capacity(count.min(64) as usize);
        for _ in 0..count {
            let len = r.u32()? as usize;
            lines.push(r.take(len)?.to_vec());
        }
        item_lines.push(lines);
    }
    let n = r.u32()?;
    let mut dyes = Vec::with_capacity(n.min(64) as usize);
    for _ in 0..n {
        dyes.push((r.string()?, r.u32()?));
    }
    Ok(TooltipData {
        attributes,
        effects,
        potions,
        item_lines,
        dyes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u16).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    #[test]
    fn the_export_reads_back() {
        let mut b = b"RTHX".to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        string(&mut b, "tooltip");
        // One attribute, one effect that changes it, one potion of it, two items.
        b.extend_from_slice(&1u32.to_le_bytes());
        string(&mut b, "minecraft:armor");
        string(&mut b, "attribute.name.armor");
        b.push(0);
        b.extend_from_slice(&1u32.to_le_bytes());
        string(&mut b, "minecraft:slowness");
        string(&mut b, "effect.minecraft.slowness");
        b.push(1);
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        string(&mut b, "minecraft:effect.slowness");
        b.extend_from_slice(&(-0.15f64).to_le_bytes());
        b.push(2);
        b.extend_from_slice(&1u32.to_le_bytes());
        string(&mut b, "minecraft:slowness");
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&1800u32.to_le_bytes());
        b.extend_from_slice(&(-1i32).to_le_bytes());
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&[8, 0, 1]);
        b.extend_from_slice(&1u32.to_le_bytes());
        string(&mut b, "white");
        b.extend_from_slice(&0xF0F0F0u32.to_le_bytes());
        let d = read_tooltip_data(&b).unwrap();
        assert_eq!(d.dyes, [("white".to_owned(), 0xF0F0F0)]);
        assert_eq!(d.attributes[0].description, "attribute.name.armor");
        assert_eq!(d.attributes[0].sentiment, 0);
        assert_eq!(
            d.effects[0].modifiers,
            [(0, "minecraft:effect.slowness".to_owned(), -0.15, 2)]
        );
        assert_eq!(d.effects[0].category, 1);
        assert_eq!(d.potions[0].effects, [(0, 1800, -1)]);
        assert_eq!(d.item_lines, [vec![], vec![vec![8u8, 0, 1]]]);
        // Another export's file, or a cut one, is refused.
        assert!(read_tooltip_data(&b[..b.len() - 1]).is_err());
        b[8] = b'x';
        assert!(read_tooltip_data(&b).is_err());
    }
}
