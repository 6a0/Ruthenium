//! A read-only zip reader over a memory-mapped file.
//!
//! The client jar and zipped resource packs are read in place: the central
//! directory is parsed once, stored entries are borrowed straight from the map
//! and deflated ones are inflated to the end of their stream, as Java's `ZipFile`
//! does (the sizes the directory gives are a guess). Zip64 archives
//! are supported; encrypted entries and methods other than stored and deflate
//! are reported as unreadable.

use std::borrow::Cow;
use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::sync::Arc;

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

use crate::limits::{Budget, Limits};

const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

enum Bytes {
    Mapped(crate::map::MappedFile),
    Owned(Vec<u8>),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Mapped(m) => m,
            Bytes::Owned(v) => v,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    method: u16,
    encrypted: bool,
    compressed: u64,
    size: u64,
    local_header: u64,
}

/// An opened archive. Entry names are kept sorted in a single contiguous string buffer
/// (`names_buf` + `name_ends`), avoiding one heap allocation per entry.
pub struct Zip {
    bytes: Bytes,
    names_buf: String,
    name_ends: Vec<u32>,
    entries: Vec<Entry>,
    /// Verified `(start, end)` data spans for untrusted archives (empty for trusted ones).
    guard_spans: Vec<(u64, u64)>,
    guard: Option<Guard>,
}

impl std::fmt::Debug for Zip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Zip")
            .field("entries", &self.entries.len())
            .finish()
    }
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

// Offsets come from the archive (a zip64 one may be near `usize::MAX`): `at + n` is
// checked, so that a reading past the end fails instead of wrapping or panicking.
fn u16_at(b: &[u8], at: usize) -> io::Result<u16> {
    b.get(at..at.checked_add(2).ok_or_else(|| bad("truncated zip"))?)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| bad("truncated zip"))
}

fn u32_at(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at.checked_add(4).ok_or_else(|| bad("truncated zip"))?)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| bad("truncated zip"))
}

fn u64_at(b: &[u8], at: usize) -> io::Result<u64> {
    b.get(at..at.checked_add(8).ok_or_else(|| bad("truncated zip"))?)
        .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
        .ok_or_else(|| bad("truncated zip"))
}

/// What an untrusted archive is read under: the limits, and the budget of its pack's load.
#[derive(Debug, Clone)]
struct Guard {
    limits: Limits,
    budget: Arc<Budget>,
}

/// Deflate's highest ratio, 1032 to 1 (a 258-byte match costs at least two bits): no
/// entry inflates to more, whatever it says.
const DEFLATE_RATIO: u64 = 1032;

impl Zip {
    /// Maps `path` and reads its central directory.
    pub fn open(path: &Path) -> io::Result<Zip> {
        Zip::parse(
            Bytes::Mapped(crate::map::MappedFile::open(path)?),
            None,
            None,
        )
    }

    /// Maps `path` and indexes only entries whose name starts with `prefix` (e.g.
    /// `"assets/"` for the vanilla client jar, skipping 22k+ unused `.class`/`data/`
    /// entries).
    pub fn open_with_prefix(path: &Path, prefix: &str) -> io::Result<Zip> {
        Zip::parse(
            Bytes::Mapped(crate::map::MappedFile::open(path)?),
            None,
            Some(prefix),
        )
    }

    /// Drops resident file-backed pages of a memory-mapped archive from process RSS.
    pub fn release_pages(&self) {
        if let Bytes::Mapped(m) = &self.bytes {
            m.release_pages();
        }
    }

    /// An archive held in memory (tests, downloaded packs).
    pub fn from_vec(bytes: Vec<u8>) -> io::Result<Zip> {
        Zip::parse(Bytes::Owned(bytes), None, None)
    }

    /// An archive whose every byte is hostile, read under `limits`, its reads taken from
    /// `budget`. Beyond the checks every archive gets, its directory must be sane: no
    /// more entries than the limit, every entry's data inside the file, before the
    /// directory, and apart from every other entry's (overlapping entries make one
    /// compressed stream count many times). Names that could mean a place outside the
    /// archive (`..`, a leading `/`, `\`, NUL) or are too long are left out; no lookup
    /// of a resource could find them in vanilla's either.
    pub fn open_untrusted(path: &Path, limits: &Limits, budget: Arc<Budget>) -> io::Result<Zip> {
        let len = std::fs::metadata(path)?.len();
        if len > limits.pack_bytes {
            return Err(bad(format!(
                "{len} bytes is larger than a pack may be ({})",
                limits.pack_bytes
            )));
        }
        let map = crate::map::MappedFile::open(path)?;
        if map.len() as u64 > limits.pack_bytes {
            return Err(bad(format!(
                "{} bytes is larger than a pack may be ({})",
                map.len(),
                limits.pack_bytes
            )));
        }
        let guard = Guard {
            limits: *limits,
            budget,
        };
        Zip::parse(Bytes::Mapped(map), Some(guard), None)
    }

    /// One file of an untrusted archive, read under `limits` without opening the whole
    /// archive: the directory is walked to find the name (the last entry of that name, as
    /// [`Self::find`] would), and only that entry's header and data are read. For a
    /// check that has to be cheap (whether a downloaded pack can be loaded); what it reads
    /// is held to the same limits as [`Self::open_untrusted`]'s reads, but the archive's
    /// other entries are not checked, so a later full opening can still refuse it.
    pub fn read_one_untrusted(
        path: &Path,
        name: &str,
        limits: &Limits,
    ) -> io::Result<Option<Vec<u8>>> {
        let len = std::fs::metadata(path)?.len();
        if len > limits.pack_bytes {
            return Err(bad(format!(
                "{len} bytes is larger than a pack may be ({})",
                limits.pack_bytes
            )));
        }
        let map = crate::map::MappedFile::open(path)?;
        if map.len() as u64 > limits.pack_bytes {
            return Err(bad(format!(
                "{} bytes is larger than a pack may be ({})",
                map.len(),
                limits.pack_bytes
            )));
        }
        let b: &[u8] = &map;
        let (start, end, _, _) = locate(b, Some(limits))?;
        let (mut at, mut seen, mut found) = (start, 0usize, None);
        while at < end {
            if u32_at(b, at)? != CENTRAL_SIG {
                return Err(bad("bad central directory entry"));
            }
            seen += 1;
            if seen > limits.zip_entries {
                return Err(bad("more entries than a pack may have"));
            }
            let (next, entry_name, entry) = central(b, at)?;
            at = next;
            if at > end {
                return Err(bad("central directory entry out of range"));
            }
            if entry_name == name.as_bytes() {
                found = Some(entry);
            }
        }
        let Some(e) = found else {
            return Ok(None);
        };
        if e.encrypted {
            return Err(bad(format!("{name} is encrypted")));
        }
        let data_span = span(b, &e, start, name)?;
        check_compressed(&e, name, limits)?;
        let c = contents(b, &e, Some(data_span), name, limits.entry_bytes)?;
        check_bloat(&e, c.len(), name)?;
        Ok(Some(c.into_owned()))
    }

    /// [`Self::open_untrusted`] for an archive held in memory (a zip inside a pack).
    pub fn from_vec_untrusted(
        bytes: Vec<u8>,
        limits: &Limits,
        budget: Arc<Budget>,
    ) -> io::Result<Zip> {
        if bytes.len() as u64 > limits.pack_bytes {
            return Err(bad("larger than a pack may be"));
        }
        let guard = Guard {
            limits: *limits,
            budget,
        };
        Zip::parse(Bytes::Owned(bytes), Some(guard), None)
    }

    fn parse(bytes: Bytes, guard: Option<Guard>, prefix: Option<&str>) -> io::Result<Zip> {
        let b: &[u8] = &bytes;
        let (start, end, count, cd_size) = locate(b, guard.as_ref().map(|g| &g.limits))?;

        // An entry takes at least 46 bytes of the directory, whatever its count says.
        let room = (cd_size / 46).min(count).min(1 << 20);
        type ParsedEntry = ((usize, usize), Entry, Option<(u64, u64)>);
        // Temporary index into `b` (name slice range in the central directory) so zero
        // per-entry heap strings are allocated during parsing!
        let mut list: Vec<ParsedEntry> = Vec::with_capacity(if prefix.is_some() {
            (room as usize) / 3
        } else {
            room as usize
        });
        let mut seen = 0usize;
        let mut at = start;
        while at < end {
            if u32_at(b, at)? != CENTRAL_SIG {
                return Err(bad("bad central directory entry"));
            }
            seen += 1;
            if let Some(g) = &guard {
                if seen & 255 == 0 && g.budget.cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "the load was cancelled",
                    ));
                }
                if seen > g.limits.zip_entries {
                    return Err(bad("more entries than a pack may have"));
                }
            }
            let (next, name_bytes, entry) = central(b, at)?;
            let name_start = name_bytes.as_ptr() as usize - b.as_ptr() as usize;
            let name_end = name_start + name_bytes.len();
            at = next;
            if at > end {
                return Err(bad("central directory entry out of range"));
            }
            let Ok(name) = std::str::from_utf8(name_bytes) else {
                continue;
            };
            let mut data_span = None;
            if let Some(g) = &guard {
                // Where its data lies, which must be inside the file and before the
                // directory. Checked for every entry, kept or not, so that none can
                // overlap another unseen.
                data_span = Some(span(b, &entry, start, name)?);
                if name.len() > g.limits.zip_name_bytes || !plain_name(name) {
                    // Spans are still checked below.
                    list.push(((0, 0), entry, data_span));
                    continue;
                }
            }
            if name.ends_with('/') {
                continue;
            }
            if let Some(pfx) = prefix
                && !name.starts_with(pfx)
            {
                continue;
            }
            list.push(((name_start, name_end), entry, data_span));
        }
        if guard.is_some() {
            let mut spans: Vec<(u64, u64)> = list
                .iter()
                .filter_map(|(_, e, ds)| Some((e.local_header, (*ds)?.1)))
                .collect();
            spans.sort_unstable();
            if spans.windows(2).any(|w| w[1].0 < w[0].1) {
                return Err(bad("entries overlap"));
            }
            // The names left out above.
            list.retain(|((s, e), _, _)| s != e);
        }
        let slice_of = |r: (usize, usize)| &b[r.0..r.1];
        list.sort_by(|a, b| slice_of(a.0).cmp(slice_of(b.0)));
        // Duplicate names: the last one in the directory wins, as in Java's `ZipFile`
        // (`getEntry` finds the last; a listing gives both, and the later replaces the
        // earlier).
        list.dedup_by(|later, earlier| {
            if slice_of(later.0) == slice_of(earlier.0) {
                std::mem::swap(later, earlier);
                true
            } else {
                false
            }
        });
        let total_name_bytes: usize = list.iter().map(|((s, e), _, _)| e - s).sum();
        let mut names_buf = String::with_capacity(total_name_bytes);
        let mut name_ends = Vec::with_capacity(list.len());
        let mut entries = Vec::with_capacity(list.len());
        let mut guard_spans = if guard.is_some() {
            Vec::with_capacity(list.len())
        } else {
            Vec::new()
        };
        for ((s, e), entry, ds) in list {
            // SAFETY: validated UTF-8 above.
            let name = unsafe { std::str::from_utf8_unchecked(&b[s..e]) };
            names_buf.push_str(name);
            name_ends.push(names_buf.len() as u32);
            entries.push(entry);
            if let Some(span) = ds {
                guard_spans.push(span);
            }
        }
        Ok(Zip {
            bytes,
            names_buf,
            name_ends,
            entries,
            guard_spans,
            guard,
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The index of a file entry.
    pub fn find(&self, name: &str) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.entries.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.name(mid).cmp(name) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    pub fn name(&self, index: usize) -> &str {
        let start = if index == 0 {
            0
        } else {
            self.name_ends[index - 1] as usize
        };
        let end = self.name_ends[index] as usize;
        &self.names_buf[start..end]
    }

    /// Indices of the file entries whose names start with `prefix`, in name order.
    pub fn with_prefix(&self, prefix: &str) -> std::ops::Range<usize> {
        let mut lo = 0usize;
        let mut hi = self.entries.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.name(mid) < prefix {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let start = lo;
        let mut end = start;
        while end < self.entries.len() && self.name(end).starts_with(prefix) {
            end += 1;
        }
        start..end
    }

    /// The limits and budget an untrusted archive is read under.
    pub fn guard(&self) -> Option<(&Limits, &Arc<Budget>)> {
        self.guard.as_ref().map(|g| (&g.limits, &g.budget))
    }

    /// The contents of entry `index`: borrowed if stored, inflated otherwise. An untrusted
    /// archive's read is taken from its load's budget.
    pub fn read(&self, index: usize) -> io::Result<Cow<'_, [u8]>> {
        self.read_inner(index, true)
    }

    /// [`Self::read`] without taking from the budget: for files read while playing, after
    /// the load (sounds). Still no larger than a file may be.
    pub fn read_on_demand(&self, index: usize) -> io::Result<Cow<'_, [u8]>> {
        self.read_inner(index, false)
    }

    fn read_inner(&self, index: usize, budgeted: bool) -> io::Result<Cow<'_, [u8]>> {
        let e = self.entries[index];
        let data_span = self.guard_spans.get(index).copied();
        let name = self.name(index);
        if e.encrypted {
            return Err(bad(format!("{name} is encrypted")));
        }
        let Some(g) = &self.guard else {
            return contents(&self.bytes, &e, data_span, name, u64::MAX);
        };
        if budgeted && g.budget.cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "the load was cancelled",
            ));
        }
        check_compressed(&e, name, &g.limits)?;
        // The size the entry gives is only a guess (see `contents`): what it could be is
        // taken before the read, and set right after it.
        let over = || {
            bad(format!(
                "{name}: the pack has inflated more than a load may ({} bytes)",
                g.limits.load_bytes
            ))
        };
        let guess = e
            .size
            .min(most_inflated(&e))
            .min(g.limits.entry_bytes)
            .max(e.compressed);
        if !budgeted {
            return contents(&self.bytes, &e, data_span, name, g.limits.entry_bytes);
        }
        if !g.budget.take_bytes(guess, &g.limits) {
            return Err(over());
        }
        let read = contents(&self.bytes, &e, data_span, name, g.limits.entry_bytes)
            .and_then(|c| check_bloat(&e, c.len(), name).map(|()| c));
        let used = read.as_ref().map_or(0, |c| c.len() as u64);
        if used < guess {
            g.budget.give_bytes(guess - used);
        } else if used > guess && !g.budget.take_bytes(used - guess, &g.limits) {
            g.budget.give_bytes(guess);
            return Err(over());
        }
        read
    }
}

/// The most an entry can hold, whatever its directory entry says: its stored bytes, or
/// what deflate's highest ratio makes of its compressed ones.
fn most_inflated(e: &Entry) -> u64 {
    if e.method == 8 {
        e.compressed
            .saturating_mul(DEFLATE_RATIO)
            .saturating_add(1024)
    } else {
        e.compressed
    }
}

/// An untrusted entry's compressed size: no larger than a file may be.
fn check_compressed(e: &Entry, name: &str, limits: &Limits) -> io::Result<()> {
    if e.compressed > limits.entry_bytes {
        return Err(bad(format!(
            "{name}: {} compressed bytes is larger than a file may be ({})",
            e.compressed, limits.entry_bytes
        )));
    }
    Ok(())
}

/// No absurd deflate bloat in an untrusted entry, now that what it inflates to is known
/// (megabytes of empty deflate blocks inflating to a few bytes are no real file). Raw
/// DEFLATE's worst-case expansion is ~0.03% (5 bytes per 64 KiB block) plus header
/// overhead, so size + size/1000 + 64 KiB passes every real stream.
fn check_bloat(e: &Entry, inflated: usize, name: &str) -> io::Result<()> {
    let inflated = inflated as u64;
    let most = inflated
        .saturating_add(inflated / 1000)
        .saturating_add(64 * 1024);
    if e.method == 8 && e.compressed > most {
        return Err(bad(format!(
            "{name}: {} compressed bytes is bloated for a {inflated}-byte entry",
            e.compressed
        )));
    }
    Ok(())
}

/// An entry's contents, no more than `max` bytes: borrowed if stored, inflated otherwise.
///
/// As Java's `ZipFile` (vanilla's reader) does, the size the directory gives is never
/// believed: a stored entry is its compressed bytes and a deflated one is inflated until
/// its stream ends. Packs "protected" by item plugins give every entry a made-up size
/// (ItemsAdder's say 1337 bytes), and a local header with another name and no checksum,
/// which Java does not look at either. The size only says where the buffer starts.
fn contents<'a>(
    b: &'a [u8],
    e: &Entry,
    data_span: Option<(u64, u64)>,
    name: &str,
    max: u64,
) -> io::Result<Cow<'a, [u8]>> {
    let data = match data_span {
        Some((from, to)) => b.get(from as usize..to as usize),
        None => {
            let lh = usize::try_from(e.local_header).map_err(|_| bad("bad offset"))?;
            if u32_at(b, lh)? != LOCAL_SIG {
                return Err(bad(format!("{name}: bad local header")));
            }
            let data =
                lh + 30 + usize::from(u16_at(b, lh + 26)?) + usize::from(u16_at(b, lh + 28)?);
            usize::try_from(e.compressed)
                .ok()
                .and_then(|len| b.get(data..data.checked_add(len)?))
        }
    }
    .ok_or_else(|| bad(format!("{name}: data out of range")))?;
    let max = usize::try_from(max).unwrap_or(usize::MAX);
    let too_large = || bad(format!("{name}: larger than a file may be ({max} bytes)"));
    match e.method {
        0 if data.len() <= max => Ok(Cow::Borrowed(data)),
        0 => Err(too_large()),
        8 => {
            let most = usize::try_from(most_inflated(e)).unwrap_or(usize::MAX);
            let guess = usize::try_from(e.size)
                .unwrap_or(usize::MAX)
                .min(most)
                .min(max)
                .min(16 << 20);
            match inflate(data, guess, max.min(most)) {
                Ok(out) => Ok(Cow::Owned(out)),
                Err(Inflate::TooLarge) => Err(too_large()),
                Err(Inflate::Corrupt) => Err(bad(format!("{name}: corrupt deflate data"))),
            }
        }
        m => Err(bad(format!("{name}: unsupported compression method {m}"))),
    }
}

/// The directory entry at `at`: where the next one begins, its name's bytes, and what
/// it says of its data (zip64's extra field read).
fn central(b: &[u8], at: usize) -> io::Result<(usize, &[u8], Entry)> {
    let flags = u16_at(b, at + 8)?;
    let method = u16_at(b, at + 10)?;
    let mut compressed = u64::from(u32_at(b, at + 20)?);
    let mut size = u64::from(u32_at(b, at + 24)?);
    let name_len = usize::from(u16_at(b, at + 28)?);
    let extra_len = usize::from(u16_at(b, at + 30)?);
    let comment_len = usize::from(u16_at(b, at + 32)?);
    let mut local_header = u64::from(u32_at(b, at + 42)?);
    let name = b
        .get(at + 46..at + 46 + name_len)
        .ok_or_else(|| bad("truncated zip"))?;
    let extra = b
        .get(at + 46 + name_len..at + 46 + name_len + extra_len)
        .ok_or_else(|| bad("truncated zip"))?;
    // Zip64 extra field: the 0xFFFFFFFF fields, in order.
    let mut x = 0;
    while x + 4 <= extra.len() {
        let id = u16_at(extra, x)?;
        let len = usize::from(u16_at(extra, x + 2)?);
        let Some(field_end) = x.checked_add(4).and_then(|s| s.checked_add(len)) else {
            return Err(bad("truncated zip64 extra"));
        };
        if id == 1 {
            let z64 = extra
                .get(x + 4..field_end)
                .ok_or_else(|| bad("truncated zip64 extra"))?;
            let mut p = 0;
            for field in [&mut size, &mut compressed, &mut local_header] {
                if *field == 0xFFFF_FFFF {
                    *field = u64_at(z64, p)?;
                    p += 8;
                }
            }
        }
        x = field_end;
    }
    let entry = Entry {
        method,
        encrypted: flags & 1 != 0,
        compressed,
        size,
        local_header,
    };
    Ok((at + 46 + name_len + extra_len + comment_len, name, entry))
}

/// Where an untrusted entry's data lies: inside the file, and before the directory
/// (which starts at `directory`).
fn span(b: &[u8], e: &Entry, directory: usize, name: &str) -> io::Result<(u64, u64)> {
    let lh = usize::try_from(e.local_header).map_err(|_| bad("bad offset"))?;
    if u32_at(b, lh)? != LOCAL_SIG {
        return Err(bad(format!("{name}: bad local header")));
    }
    let data = lh + 30 + usize::from(u16_at(b, lh + 26)?) + usize::from(u16_at(b, lh + 28)?);
    let data_end = usize::try_from(e.compressed)
        .ok()
        .and_then(|c| data.checked_add(c))
        .filter(|&end| end <= directory)
        .ok_or_else(|| bad(format!("{name}: data out of range")))?;
    Ok((data as u64, data_end as u64))
}

/// Where an archive's directory is: its start and end, and the entries and bytes its
/// end record says it has. Under `limits` (an untrusted archive) the directory must end
/// before its end record and claim no more entries than an archive may have.
fn locate(b: &[u8], limits: Option<&Limits>) -> io::Result<(usize, usize, u64, u64)> {
    if b.len() < 22 {
        return Err(bad("not a zip file"));
    }
    // The end record is the last 22 bytes plus a comment of up to 64 KiB.
    let lowest = b.len().saturating_sub(22 + 0xFFFF);
    let eocd = (lowest..=b.len() - 22)
        .rev()
        .find(|&i| u32_at(b, i).is_ok_and(|s| s == EOCD_SIG))
        .ok_or_else(|| bad("no end of central directory"))?;
    let mut count = u64::from(u16_at(b, eocd + 10)?);
    let mut cd_size = u64::from(u32_at(b, eocd + 12)?);
    let mut cd_offset = u64::from(u32_at(b, eocd + 16)?);
    // Where the directory must end: at the end record, or at the zip64 one.
    let mut cd_limit = eocd;
    if eocd >= 20 && u32_at(b, eocd - 20)? == ZIP64_LOCATOR_SIG {
        let z64 = usize::try_from(u64_at(b, eocd - 12)?).map_err(|_| bad("bad zip64"))?;
        if z64 >= eocd - 20 || u32_at(b, z64)? != ZIP64_EOCD_SIG {
            return Err(bad("bad zip64 end record"));
        }
        count = u64_at(b, z64 + 32)?;
        cd_size = u64_at(b, z64 + 40)?;
        cd_offset = u64_at(b, z64 + 48)?;
        cd_limit = z64;
    }
    let start = usize::try_from(cd_offset).map_err(|_| bad("bad offset"))?;
    let end = start
        .checked_add(usize::try_from(cd_size).map_err(|_| bad("bad size"))?)
        .filter(|&e| e <= b.len())
        .ok_or_else(|| bad("central directory out of range"))?;
    if let Some(limits) = limits {
        if end > cd_limit {
            return Err(bad("central directory overlaps its end record"));
        }
        if count > limits.zip_entries as u64 {
            return Err(bad(format!(
                "{count} entries is more than a pack may have ({})",
                limits.zip_entries
            )));
        }
    }
    Ok((start, end, count, cd_size))
}

/// A name that means a place inside the archive only: no `.` or `..` segment, no empty
/// segment (`//`), no leading `/`, no backslash or NUL.
fn plain_name(name: &str) -> bool {
    if name.starts_with('/') || name.contains(['\\', '\0']) {
        return false;
    }
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    !trimmed.is_empty()
        && trimmed
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

enum Inflate {
    Corrupt,
    TooLarge,
}

thread_local! {
    /// Thread-local reusable DEFLATE decompressor (~10 KiB) so reading thousands of
    /// entries from the client jar / resource packs avoids repeated heap allocations.
    static INFLATE_STATE: RefCell<Box<DecompressorOxide>> = RefCell::new(Box::default());
}

/// Raw DEFLATE `data` inflated to its end, in a buffer that starts at `guess` bytes (one
/// pass when the size given was true) and grows to at most `max`.
fn inflate(data: &[u8], guess: usize, max: usize) -> Result<Vec<u8>, Inflate> {
    INFLATE_STATE.with(|cell| {
        let mut state = cell.borrow_mut();
        state.init();
        let mut out = vec![0u8; guess];
        let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
        let (mut read, mut written) = (0, 0);
        loop {
            let (status, r, w) = decompress(&mut state, &data[read..], &mut out, written, flags);
            read += r;
            written += w;
            match status {
                TINFLStatus::Done => {
                    out.truncate(written);
                    if out.capacity() > written.saturating_mul(2) {
                        out.shrink_to_fit();
                    }
                    return Ok(out);
                }
                TINFLStatus::HasMoreOutput if out.len() < max => {
                    let grown = out.len().saturating_mul(2).max(4096).min(max);
                    out.resize(grown, 0);
                }
                TINFLStatus::HasMoreOutput => return Err(Inflate::TooLarge),
                _ => return Err(Inflate::Corrupt),
            }
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal zip writer for tests: `(name, contents, deflate?)`.
    pub(crate) fn build(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, contents, deflate) in files {
            let data = if *deflate {
                miniz_oxide::deflate::compress_to_vec(contents, 6)
            } else {
                contents.to_vec()
            };
            let method: u16 = if *deflate { 8 } else { 0 };
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL_SIG.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]); // time, date, crc (unchecked)
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(contents.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&data);

            central.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(contents.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attrs
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_stored_and_deflated_entries() {
        let long = b"abcabcabcabcabcabcabcabcabcabc".repeat(50);
        let bytes = build(&[
            ("b/two.txt", b"two", false),
            ("a/one.txt", &long, true),
            ("b/three.txt", b"three", true),
        ]);
        let zip = Zip::from_vec(bytes).unwrap();
        assert_eq!(zip.len(), 3);
        let one = zip.find("a/one.txt").unwrap();
        assert_eq!(&*zip.read(one).unwrap(), &long[..]);
        assert!(matches!(
            zip.read(zip.find("b/two.txt").unwrap()).unwrap(),
            Cow::Borrowed(b"two")
        ));
        let b: Vec<&str> = zip.with_prefix("b/").map(|i| zip.name(i)).collect();
        assert_eq!(b, ["b/three.txt", "b/two.txt"]);
        assert!(zip.find("c").is_none());
        assert_eq!(zip.with_prefix("c/").len(), 0);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Zip::from_vec(vec![0; 100]).is_err());
    }
}
