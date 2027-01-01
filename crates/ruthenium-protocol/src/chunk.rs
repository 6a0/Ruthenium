//! The sections of a chunk as the server sends them (`ClientboundLevelChunkPacketData`'s
//! buffer, `ClientboundChunksBiomesPacket`'s): each section's block-state and biome
//! paletted containers, expanded into one value per block or per 4×4×4 cell.
//!
//! The connection thread reads them (research 01 §12.1: a chunk's sections are the
//! largest decode the client does), so the game thread only puts them in the level.
//! What it needs to read them it knows from the configuration: the block-state palette
//! is the version's, the biome palette's width is the biome registry's, which only
//! changes in a configuration, while the connection waits for the game thread
//! ([`Sections::read`]). How many sections a chunk has depends on the dimension, which
//! the connection thread doesn't follow, so it reads as many as the buffer holds and the
//! level takes the ones it has room for ([`Sections::take`]), as `replaceWithPacketData`
//! reads only those.

use std::sync::Arc;

use crate::wire::{ENTRY, Reader, WireError};

/// Bits per entry of a global palette (`Mth.ceillog2` of the registry's size).
pub fn global_bits(count: usize) -> u32 {
    usize::BITS - (count.max(1) - 1).leading_zeros()
}

/// The global block-state palette's width in this version.
pub fn state_bits() -> u32 {
    global_bits(ruthenium_data::v26_3::blocks::STATE_COUNT)
}

/// Compact 4-bit paletted section storage for `2..=16` distinct block states (2,088 bytes
/// vs 8,192 bytes for `Dense`). Two blocks are packed per byte: even index in the low
/// nibble, odd index in the high nibble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paletted4 {
    len: u8,
    palette: [u16; 16],
    data: [u8; 2048],
}

/// Compact 8-bit paletted section storage for `17..=256` distinct block states (~4.2 KiB
/// vs 8,192 bytes for `Dense`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paletted8 {
    palette: Vec<u16>,
    data: [u8; 4096],
}

/// A section's block states: one state for all of it, a compact 4-bit or 8-bit palette
/// matching the network container, or one `u16` per block (x fastest, then z, then y).
#[derive(Debug, Clone)]
pub enum BlockPlane {
    Uniform(u16),
    Paletted4(Arc<Paletted4>),
    Paletted8(Arc<Paletted8>),
    Dense(Arc<[u16; 4096]>),
}

impl PartialEq for BlockPlane {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (BlockPlane::Uniform(a), BlockPlane::Uniform(b)) => a == b,
            (BlockPlane::Paletted4(a), BlockPlane::Paletted4(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.len == b.len
                        && a.palette[..a.len as usize] == b.palette[..b.len as usize]
                        && a.data == b.data)
            }
            (BlockPlane::Paletted8(a), BlockPlane::Paletted8(b)) => {
                Arc::ptr_eq(a, b) || (a.palette == b.palette && a.data == b.data)
            }
            (BlockPlane::Dense(a), BlockPlane::Dense(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => {
                let mut ra = [0u16; 16];
                let mut rb = [0u16; 16];
                for y in 0..16 {
                    for z in 0..16 {
                        self.copy_row(y, z, &mut ra);
                        other.copy_row(y, z, &mut rb);
                        if ra != rb {
                            return false;
                        }
                    }
                }
                true
            }
        }
    }
}

impl BlockPlane {
    #[inline]
    pub fn is_uniform(&self) -> bool {
        matches!(self, BlockPlane::Uniform(_))
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> u16 {
        let i = ((y << 8) | (z << 4) | x) as usize;
        match self {
            BlockPlane::Uniform(s) => *s,
            BlockPlane::Paletted4(p) => {
                let byte = p.data[i >> 1];
                let idx = ((byte >> ((i & 1) << 2)) & 0xF) as usize;
                p.palette[idx]
            }
            BlockPlane::Paletted8(p) => p.palette[usize::from(p.data[i])],
            BlockPlane::Dense(a) => a[i],
        }
    }

    /// Unpacks the 16 block states along `x = 0..16` at `(y, z)` into `dst`.
    #[inline]
    pub fn copy_row(&self, y: i32, z: i32, dst: &mut [u16; 16]) {
        let src = ((y << 8) | (z << 4)) as usize;
        match self {
            BlockPlane::Uniform(s) => dst.fill(*s),
            BlockPlane::Paletted4(p) => {
                let bytes = &p.data[src >> 1..(src >> 1) + 8];
                let pal = &p.palette;
                for (k, &b) in bytes.iter().enumerate() {
                    dst[k * 2] = pal[usize::from(b & 0xF)];
                    dst[k * 2 + 1] = pal[usize::from(b >> 4)];
                }
            }
            BlockPlane::Paletted8(p) => {
                let bytes = &p.data[src..src + 16];
                let pal = &p.palette;
                for (d, &b) in dst.iter_mut().zip(bytes) {
                    *d = pal[usize::from(b)];
                }
            }
            BlockPlane::Dense(a) => dst.copy_from_slice(&a[src..src + 16]),
        }
    }

    /// Calls `f(cell_index, state)` for every block whose state satisfies `pred`, skipping
    /// the entire 4,096-block scan in O(palette) when no palette entry matches.
    pub fn for_each_matching(
        &self,
        mut pred: impl FnMut(u16) -> bool,
        mut f: impl FnMut(usize, u16),
    ) {
        match self {
            BlockPlane::Uniform(s) => {
                if pred(*s) {
                    for i in 0..4096 {
                        f(i, *s);
                    }
                }
            }
            BlockPlane::Paletted4(p) => {
                let mut mask = 0u16;
                for (i, &state) in p.palette[..usize::from(p.len)].iter().enumerate() {
                    if pred(state) {
                        mask |= 1u16 << i;
                    }
                }
                if mask == 0 {
                    return;
                }
                for (bi, &b) in p.data.iter().enumerate() {
                    let lo = usize::from(b & 0xF);
                    if (mask & (1u16 << lo)) != 0 {
                        f(bi * 2, p.palette[lo]);
                    }
                    let hi = usize::from(b >> 4);
                    if (mask & (1u16 << hi)) != 0 {
                        f(bi * 2 + 1, p.palette[hi]);
                    }
                }
            }
            BlockPlane::Paletted8(p) => {
                if !p.palette.iter().any(|&s| pred(s)) {
                    return;
                }
                let mut bits = [0u64; 4];
                for (i, &s) in p.palette.iter().enumerate() {
                    if pred(s) {
                        bits[i >> 6] |= 1u64 << (i & 63);
                    }
                }
                for (idx, &b) in p.data.iter().enumerate() {
                    let i = usize::from(b);
                    if (bits[i >> 6] & (1u64 << (i & 63))) != 0 {
                        f(idx, p.palette[i]);
                    }
                }
            }
            BlockPlane::Dense(a) => {
                for (idx, &s) in a.iter().enumerate() {
                    if pred(s) {
                        f(idx, s);
                    }
                }
            }
        }
    }

    pub fn set(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let i = ((y << 8) | (z << 4) | x) as usize;
        match self {
            BlockPlane::Uniform(s) => {
                if *s == state {
                    return;
                }
                let mut palette = [0u16; 16];
                palette[0] = *s;
                palette[1] = state;
                let mut data = [0u8; 2048];
                data[i >> 1] = 1u8 << ((i & 1) << 2);
                *self = BlockPlane::Paletted4(Arc::new(Paletted4 {
                    len: 2,
                    palette,
                    data,
                }));
            }
            BlockPlane::Paletted4(arc) => {
                let len = usize::from(arc.len);
                let existing = arc.palette[..len].iter().position(|&v| v == state);
                if let Some(idx) = existing {
                    let p = Arc::make_mut(arc);
                    let shift = (i & 1) << 2;
                    let slot = &mut p.data[i >> 1];
                    *slot = (*slot & !(0xFu8 << shift)) | ((idx as u8) << shift);
                } else if len < 16 {
                    let p = Arc::make_mut(arc);
                    p.palette[len] = state;
                    p.len = (len + 1) as u8;
                    let shift = (i & 1) << 2;
                    let slot = &mut p.data[i >> 1];
                    *slot = (*slot & !(0xFu8 << shift)) | ((len as u8) << shift);
                } else {
                    // Promote 4-bit palette to 8-bit palette.
                    let mut palette = Vec::with_capacity(32);
                    palette.extend_from_slice(&arc.palette);
                    palette.push(state);
                    let mut data = [0u8; 4096];
                    for (bi, &b) in arc.data.iter().enumerate() {
                        data[bi * 2] = b & 0xF;
                        data[bi * 2 + 1] = b >> 4;
                    }
                    data[i] = 16;
                    *self = BlockPlane::Paletted8(Arc::new(Paletted8 { palette, data }));
                }
            }
            BlockPlane::Paletted8(arc) => {
                let existing = arc.palette.iter().position(|&v| v == state);
                if let Some(idx) = existing {
                    Arc::make_mut(arc).data[i] = idx as u8;
                } else if arc.palette.len() < 256 {
                    let p = Arc::make_mut(arc);
                    let idx = p.palette.len() as u8;
                    p.palette.push(state);
                    p.data[i] = idx;
                } else {
                    // Promote 8-bit palette to full u16 Dense array.
                    let mut out = [0u16; 4096];
                    for (d, &b) in out.iter_mut().zip(arc.data.iter()) {
                        *d = arc.palette[usize::from(b)];
                    }
                    out[i] = state;
                    *self = BlockPlane::Dense(Arc::new(out));
                }
            }
            BlockPlane::Dense(a) => {
                Arc::make_mut(a)[i] = state;
            }
        }
    }

    /// Whether two planes are the same storage (or the same single state): nothing was
    /// copied between them.
    pub fn shares(&self, other: &BlockPlane) -> bool {
        match (self, other) {
            (BlockPlane::Uniform(a), BlockPlane::Uniform(b)) => a == b,
            (BlockPlane::Paletted4(a), BlockPlane::Paletted4(b)) => Arc::ptr_eq(a, b),
            (BlockPlane::Paletted8(a), BlockPlane::Paletted8(b)) => Arc::ptr_eq(a, b),
            (BlockPlane::Dense(a), BlockPlane::Dense(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// A section's biomes: one per 4×4×4 cell (`PalettedContainer` for biomes, x fastest,
/// then z, then y).
#[derive(Debug, Clone, PartialEq)]
pub enum BiomePlane {
    Uniform(u16),
    Dense(Arc<[u16; 64]>),
}

impl BiomePlane {
    pub fn get(&self, x: i32, y: i32, z: i32) -> u16 {
        match self {
            BiomePlane::Uniform(b) => *b,
            BiomePlane::Dense(a) => a[((y << 4) | (z << 2) | x) as usize],
        }
    }

    /// Sets one cell's biome; whether it changed.
    pub fn set(&mut self, x: i32, y: i32, z: i32, biome: u16) -> bool {
        if self.get(x, y, z) == biome {
            return false;
        }
        if let BiomePlane::Uniform(b) = *self {
            *self = BiomePlane::Dense(Arc::new([b; 64]));
        }
        if let BiomePlane::Dense(a) = self {
            Arc::make_mut(a)[((y << 4) | (z << 2) | x) as usize] = biome;
        }
        true
    }

    pub fn shares(&self, other: &BiomePlane) -> bool {
        match (self, other) {
            (BiomePlane::Uniform(a), BiomePlane::Uniform(b)) => a == b,
            (BiomePlane::Dense(a), BiomePlane::Dense(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// One section of a chunk packet: its non-air block count (`nonEmptyBlockCount`, the
/// fluid count after it is skipped), its blocks and its biomes.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub non_air: u16,
    pub blocks: BlockPlane,
    pub biomes: BiomePlane,
}

/// A buffer of sections, read or not.
#[derive(Debug, Clone, PartialEq)]
pub enum Sections {
    /// As it came: read where it is taken.
    Raw(Vec<u8>),
    /// Read with this biome palette width: every section up to the end of the buffer or
    /// to the first that doesn't read, with the reason it didn't.
    Read {
        biome_bits: u32,
        sections: Vec<Section>,
        error: Option<WireError>,
    },
}

impl From<Vec<u8>> for Sections {
    fn from(data: Vec<u8>) -> Sections {
        Sections::Raw(data)
    }
}

impl Sections {
    /// Reads a raw buffer now (the connection thread). Returns about what the sections
    /// take in memory besides the buffer's bytes.
    pub fn read(&mut self, biome_bits: u32) -> usize {
        let Sections::Raw(data) = self else {
            return 0;
        };
        let mut r = Reader::new(data);
        // (A section is at least 8 bytes.)
        let mut sections = Vec::with_capacity(data.len().div_ceil(8).min(32));
        let mut error = None;
        while r.remaining() > 0 {
            match read_section(&mut r, biome_bits) {
                Ok(s) => sections.push(s),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        let taken = sections.len() * ENTRY;
        *self = Sections::Read {
            biome_bits,
            sections,
            error,
        };
        taken
    }

    /// The first `n` sections (`replaceWithPacketData`: one for each of the level's;
    /// the rest of the buffer is never read), reading them now if they weren't. Fails as
    /// reading the `n` in order would.
    pub fn take(self, n: usize, biome_bits: u32) -> Result<Vec<Section>, WireError> {
        match self {
            Sections::Raw(data) => {
                let mut r = Reader::new(&data);
                (0..n).map(|_| read_section(&mut r, biome_bits)).collect()
            }
            Sections::Read {
                biome_bits: read_with,
                mut sections,
                error,
            } => {
                if read_with != biome_bits {
                    return Err(WireError::Invalid(
                        "sections read with another biome palette width than the level's",
                    ));
                }
                if sections.len() < n {
                    // The buffer ended where a section's counts would be, or a section
                    // didn't read.
                    return Err(error.unwrap_or(WireError::Truncated));
                }
                sections.truncate(n);
                Ok(sections)
            }
        }
    }
}

/// A buffer of biome containers alone (`ClientboundChunksBiomesPacket`'s), read or not.
#[derive(Debug, Clone, PartialEq)]
pub enum Biomes {
    Raw(Vec<u8>),
    Read {
        biome_bits: u32,
        biomes: Vec<BiomePlane>,
        error: Option<WireError>,
    },
}

impl From<Vec<u8>> for Biomes {
    fn from(data: Vec<u8>) -> Biomes {
        Biomes::Raw(data)
    }
}

impl Biomes {
    /// Reads a raw buffer now (the connection thread), as [`Sections::read`].
    pub fn read(&mut self, biome_bits: u32) -> usize {
        let Biomes::Raw(data) = self else {
            return 0;
        };
        let mut r = Reader::new(data);
        // (A container is at least 2 bytes.)
        let mut biomes = Vec::with_capacity(data.len().div_ceil(2).min(32));
        let mut error = None;
        while r.remaining() > 0 {
            match read_biomes(&mut r, biome_bits) {
                Ok(b) => biomes.push(b),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        let taken = biomes.len() * ENTRY;
        *self = Biomes::Read {
            biome_bits,
            biomes,
            error,
        };
        taken
    }

    /// The first `n` containers (`replaceBiomes`: one for each of the chunk's sections),
    /// as [`Sections::take`].
    pub fn take(self, n: usize, biome_bits: u32) -> Result<Vec<BiomePlane>, WireError> {
        match self {
            Biomes::Raw(data) => {
                let mut r = Reader::new(&data);
                (0..n).map(|_| read_biomes(&mut r, biome_bits)).collect()
            }
            Biomes::Read {
                biome_bits: read_with,
                mut biomes,
                error,
            } => {
                if read_with != biome_bits {
                    return Err(WireError::Invalid(
                        "biomes read with another palette width than the level's",
                    ));
                }
                if biomes.len() < n {
                    return Err(error.unwrap_or(WireError::Truncated));
                }
                biomes.truncate(n);
                Ok(biomes)
            }
        }
    }
}

/// One section: the non-air block count, the fluid count, the block states, the biomes.
fn read_section(r: &mut Reader<'_>, biome_bits: u32) -> Result<Section, WireError> {
    let counts = r.bytes(4)?;
    let non_air = i16::from_be_bytes([counts[0], counts[1]]).max(0) as u16;
    let blocks = read_states(r, state_bits())?;
    let biomes = read_biomes(r, biome_bits)?;
    Ok(Section {
        non_air,
        blocks,
        biomes,
    })
}

/// A block-state paletted container, expanded.
pub fn read_states(r: &mut Reader<'_>, global: u32) -> Result<BlockPlane, WireError> {
    let bits = u32::from(r.u8()?);
    // `Strategy.createForBlockStates`: 0 single, 1-4 linear at 4 bits, 5-8 hashmap,
    // more: the global palette at its own width in memory.
    let (stored, palette) = match bits {
        0 => {
            let v = r.varint()?;
            return Ok(BlockPlane::Uniform(v as u16));
        }
        1..=8 => {
            let n = r.count(4096)?;
            let mut p = Vec::with_capacity(n);
            for _ in 0..n {
                p.push(r.varint()? as u16);
            }
            (bits.max(4), Some(p))
        }
        _ => (global, None),
    };
    let per_long = 64 / stored;
    let longs = 4096_u32.div_ceil(per_long) as usize;
    let raw = r.bytes(longs * 8)?;
    let mask = (1u64 << stored) - 1;
    if let Some(p) = palette {
        let p_len = p.len();
        if p_len <= 16 {
            let mut pal = [0u16; 16];
            pal[..p_len].copy_from_slice(&p);
            let mut data = [0u8; 2048];
            if stored == 4 {
                // 16 nibbles per u64 (8 bytes), exact 1:1 with `[u8; 2048]`.
                for (cell, dst) in data.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                    let mut word =
                        u64::from_be_bytes(raw[cell * 8..cell * 8 + 8].try_into().unwrap());
                    for byte in dst.iter_mut() {
                        let lo = (word & 0xF) as usize;
                        let hi = ((word >> 4) & 0xF) as usize;
                        if lo >= p_len || hi >= p_len {
                            return Err(WireError::Invalid("palette index"));
                        }
                        *byte = (lo as u8) | ((hi as u8) << 4);
                        word >>= 8;
                    }
                }
            } else {
                let mut i = 0usize;
                let per = per_long as usize;
                for raw_word in raw.as_chunks::<8>().0 {
                    let mut word = u64::from_be_bytes(*raw_word);
                    let take = per.min(4096 - i);
                    for _ in 0..take {
                        let index = (word & mask) as usize;
                        if index >= p_len {
                            return Err(WireError::Invalid("palette index"));
                        }
                        data[i >> 1] |= (index as u8) << ((i & 1) << 2);
                        word >>= stored;
                        i += 1;
                    }
                }
            }
            return Ok(BlockPlane::Paletted4(Arc::new(Paletted4 {
                len: p_len as u8,
                palette: pal,
                data,
            })));
        }
        if p_len <= 256 {
            let mut data = [0u8; 4096];
            let mut i = 0usize;
            let per = per_long as usize;
            for raw_word in raw.as_chunks::<8>().0 {
                let mut word = u64::from_be_bytes(*raw_word);
                let take = per.min(4096 - i);
                for d in &mut data[i..i + take] {
                    let index = (word & mask) as usize;
                    if index >= p_len {
                        return Err(WireError::Invalid("palette index"));
                    }
                    *d = index as u8;
                    word >>= stored;
                }
                i += take;
            }
            return Ok(BlockPlane::Paletted8(Arc::new(Paletted8 {
                palette: p,
                data,
            })));
        }
        let mut out = [0u16; 4096];
        let mut i = 0usize;
        let per = per_long as usize;
        for raw_word in raw.as_chunks::<8>().0 {
            let mut word = u64::from_be_bytes(*raw_word);
            let take = per.min(4096 - i);
            for v in &mut out[i..i + take] {
                let index = (word & mask) as usize;
                *v = *p.get(index).ok_or(WireError::Invalid("palette index"))?;
                word >>= stored;
            }
            i += take;
        }
        return Ok(BlockPlane::Dense(Arc::new(out)));
    }
    let mut out = [0u16; 4096];
    let mut i = 0usize;
    let per = per_long as usize;
    for raw_word in raw.as_chunks::<8>().0 {
        let mut word = u64::from_be_bytes(*raw_word);
        let take = per.min(4096 - i);
        for v in &mut out[i..i + take] {
            *v = (word & mask) as u16;
            word >>= stored;
        }
        i += take;
    }
    Ok(BlockPlane::Dense(Arc::new(out)))
}

/// Reads a biome paletted container (`Strategy.createForBiomes`: 0 single, 1-3
/// linear, more: global).
pub fn read_biomes(r: &mut Reader<'_>, global: u32) -> Result<BiomePlane, WireError> {
    let bits = u32::from(r.u8()?);
    let (stored, palette) = match bits {
        0 => {
            let id = r.varint()?;
            return Ok(BiomePlane::Uniform(
                u16::try_from(id).map_err(|_| WireError::Invalid("biome id"))?,
            ));
        }
        1..=3 => {
            let n = r.count(64)?;
            let mut p = Vec::with_capacity(n);
            for _ in 0..n {
                p.push(u16::try_from(r.varint()?).map_err(|_| WireError::Invalid("biome id"))?);
            }
            (bits, Some(p))
        }
        _ => (global.max(1), None),
    };
    let per_long = 64 / stored;
    let raw = r.bytes(64_u32.div_ceil(per_long) as usize * 8)?;
    let mask = (1u64 << stored) - 1;
    let mut out = [0u16; 64];
    let mut i = 0usize;
    let per = per_long as usize;
    for raw_word in raw.as_chunks::<8>().0 {
        let mut word = u64::from_be_bytes(*raw_word);
        let take = per.min(64 - i);
        for v in &mut out[i..i + take] {
            let index = (word & mask) as usize;
            *v = match &palette {
                Some(p) => *p
                    .get(index)
                    .ok_or(WireError::Invalid("biome palette index"))?,
                None => index as u16,
            };
            word >>= stored;
        }
        i += take;
    }
    Ok(BiomePlane::Dense(Arc::new(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire;

    /// A block-state container: all `state`, or with block 0 `first` (a linear palette).
    fn states(out: &mut Vec<u8>, state: u16, first: Option<u16>) {
        match first {
            None => {
                out.push(0);
                wire::write_varint(out, i32::from(state));
            }
            Some(f) => {
                out.push(4);
                wire::write_varint(out, 2);
                wire::write_varint(out, i32::from(state));
                wire::write_varint(out, i32::from(f));
                // 16 entries a long: block 0 takes palette entry 1.
                for i in 0..256 {
                    wire::write_i64(out, i64::from(i == 0));
                }
            }
        }
    }

    /// A biome container: all `biome`, or with cell 0 `first` (a linear palette).
    fn biomes(out: &mut Vec<u8>, biome: u16, first: Option<u16>) {
        match first {
            None => {
                out.push(0);
                wire::write_varint(out, i32::from(biome));
            }
            Some(f) => {
                out.push(1);
                wire::write_varint(out, 2);
                wire::write_varint(out, i32::from(biome));
                wire::write_varint(out, i32::from(f));
                wire::write_i64(out, 1);
            }
        }
    }

    fn section(out: &mut Vec<u8>, non_air: i16, first: Option<u16>, biome: Option<u16>) {
        out.extend(non_air.to_be_bytes());
        out.extend(0_i16.to_be_bytes());
        states(out, 1, first);
        biomes(out, 2, biome);
    }

    /// Three sections: uniform, a linear block palette, a linear biome palette.
    fn three() -> Vec<u8> {
        let mut b = Vec::new();
        section(&mut b, 4096, None, None);
        section(&mut b, 4096, Some(9), None);
        section(&mut b, -3, None, Some(5));
        b
    }

    fn read(data: Vec<u8>, bits: u32) -> Sections {
        let mut s = Sections::Raw(data);
        s.read(bits);
        s
    }

    #[test]
    fn sections_read_ahead_are_the_ones_read_in_place() {
        let raw = Sections::Raw(three());
        let ahead = read(three(), 6);
        let Sections::Read {
            sections, error, ..
        } = &ahead
        else {
            panic!("not read");
        };
        assert_eq!((sections.len(), error), (3, &None));
        let s = raw.clone().take(3, 6).unwrap();
        assert_eq!(s[0].blocks, BlockPlane::Uniform(1));
        assert_eq!((s[1].blocks.get(0, 0, 0), s[1].blocks.get(1, 0, 0)), (9, 1));
        assert_eq!((s[2].biomes.get(0, 0, 0), s[2].biomes.get(1, 0, 0)), (5, 2));
        assert_eq!(
            s.iter().map(|s| s.non_air).collect::<Vec<_>>(),
            [4096, 4096, 0]
        );
        // As many as the level has, or fewer; one more than the buffer holds fails the
        // same way both ways.
        for n in 0..=4 {
            assert_eq!(
                raw.clone().take(n, 6),
                ahead.clone().take(n, 6),
                "{n} sections"
            );
        }
        assert_eq!(ahead.take(4, 6), Err(WireError::Truncated));
    }

    #[test]
    fn a_section_that_doesnt_read_fails_only_a_level_that_reaches_it() {
        // Junk behind two sections: a level of two never reads it.
        let mut junk = three();
        junk.truncate(junk.len() - 1);
        for n in 0..=3 {
            let raw = Sections::Raw(junk.clone()).take(n, 6);
            assert_eq!(raw, read(junk.clone(), 6).take(n, 6), "{n} sections");
            assert_eq!(raw.is_ok(), n < 3);
        }
        // A palette index past the palette's end, in the second section.
        let mut bad = Vec::new();
        section(&mut bad, 4096, None, None);
        bad.extend([0x10, 0, 0, 0]);
        bad.push(4);
        wire::write_varint(&mut bad, 1);
        wire::write_varint(&mut bad, 1);
        for i in 0..256 {
            wire::write_i64(&mut bad, i64::from(i == 0) * 3);
        }
        biomes(&mut bad, 2, None);
        let ahead = read(bad.clone(), 6);
        assert!(ahead.clone().take(1, 6).is_ok());
        assert_eq!(ahead.take(2, 6), Err(WireError::Invalid("palette index")));
        assert_eq!(
            Sections::Raw(bad).take(2, 6),
            Err(WireError::Invalid("palette index"))
        );
    }

    #[test]
    fn global_biome_palettes_are_the_registrys_width() {
        // A bits byte over 3 means the registry's width, whatever it says: 7 bits, 9 a
        // long, 8 longs.
        let mut b = vec![0x10, 0, 0, 0];
        states(&mut b, 1, None);
        b.push(4);
        wire::write_i64(&mut b, 70);
        wire::write_i64(&mut b, 5);
        for _ in 0..6 {
            wire::write_i64(&mut b, 0);
        }
        let s = read(b.clone(), 7).take(1, 7).unwrap();
        assert_eq!(
            (s[0].biomes.get(0, 0, 0), s[0].biomes.get(1, 0, 2)),
            (70, 5)
        );
        // Read at another width than the level's: refused, not misread.
        assert_eq!(
            read(b, 6).take(1, 7),
            Err(WireError::Invalid(
                "sections read with another biome palette width than the level's"
            ))
        );
    }

    #[test]
    fn biomes_alone_read_ahead_as_in_place() {
        let mut b = Vec::new();
        biomes(&mut b, 2, None);
        biomes(&mut b, 3, Some(8));
        let mut ahead = Biomes::Raw(b.clone());
        ahead.read(6);
        for n in 0..=3 {
            assert_eq!(
                Biomes::Raw(b.clone()).take(n, 6),
                ahead.clone().take(n, 6),
                "{n} sections"
            );
        }
        let got = ahead.clone().take(2, 6).unwrap();
        assert_eq!(got[0], BiomePlane::Uniform(2));
        assert_eq!((got[1].get(0, 0, 0), got[1].get(0, 0, 1)), (8, 3));
        assert_eq!(ahead.clone().take(3, 6), Err(WireError::Truncated));
        assert!(matches!(ahead.take(2, 5), Err(WireError::Invalid(_))));
    }

    #[test]
    fn paletted_block_plane_promotes_and_copies_rows() {
        let mut p = BlockPlane::Uniform(7);
        assert!(p.is_uniform());
        assert_eq!(p.get(3, 5, 9), 7);

        // Uniform -> Paletted4 on first distinct write.
        p.set(3, 5, 9, 42);
        assert!(matches!(p, BlockPlane::Paletted4(_)));
        assert_eq!(p.get(3, 5, 9), 42);
        assert_eq!(p.get(0, 0, 0), 7);

        // Fill up to 16 distinct states: stays Paletted4.
        for k in 2..16u16 {
            p.set(k as i32, 0, 0, 100 + k);
        }
        assert!(matches!(p, BlockPlane::Paletted4(_)));

        // 17th distinct state promotes Paletted4 -> Paletted8.
        p.set(0, 1, 0, 500);
        assert!(matches!(p, BlockPlane::Paletted8(_)));
        assert_eq!(p.get(3, 5, 9), 42);
        assert_eq!(p.get(0, 1, 0), 500);

        // Row copy matches element-wise get.
        let mut row = [0u16; 16];
        p.copy_row(5, 9, &mut row);
        for (x, &cell) in row.iter().enumerate() {
            assert_eq!(cell, p.get(x as i32, 5, 9));
        }

        // Fill > 256 distinct states promotes Paletted8 -> Dense.
        for (idx, s) in (1000..1260u16).enumerate() {
            let x = (idx & 15) as i32;
            let z = ((idx >> 4) & 15) as i32;
            let y = 2 + (idx >> 8) as i32;
            p.set(x, y, z, s);
        }
        assert!(matches!(p, BlockPlane::Dense(_)));
        assert_eq!(p.get(3, 5, 9), 42);
        assert_eq!(p.get(0, 1, 0), 500);

        // for_each_matching finds exact cells across every representation.
        let mut hits = Vec::new();
        p.for_each_matching(|s| s == 42 || s == 500, |i, s| hits.push((i, s)));
        hits.sort_unstable();
        assert_eq!(hits, vec![(1 << 8, 500), ((5 << 8) | (9 << 4) | 3, 42)]);
    }
}
