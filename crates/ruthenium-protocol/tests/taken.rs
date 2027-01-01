//! What a packet is read into takes no more memory than it is weighed for, give or take
//! the doubling of lists: a server could otherwise fill the memory with packets of tiny
//! entries, whatever the queue between the threads holds. Measured by a global allocator
//! that counts the reading thread's bytes.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use ruthenium_data::v26_3::packets::play::Clientbound as Id;
use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::packets::play::Clientbound;
use ruthenium_protocol::wire::{self, MAX_TAKEN, WireError};

struct Counting;

thread_local! {
    static HELD: Cell<isize> = const { Cell::new(0) };
    static MOST: Cell<isize> = const { Cell::new(0) };
}

fn count(bytes: isize) {
    let _ = HELD.try_with(|h| {
        h.set(h.get() + bytes);
        let _ = MOST.try_with(|m| m.set(m.get().max(h.get())));
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        // SAFETY: forwarded as given.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        // SAFETY: forwarded as given.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What `read` returns, the bytes it holds and the most that were held meanwhile.
fn held<T>(read: impl FnOnce() -> T) -> (T, usize, usize) {
    let before = HELD.get();
    MOST.set(before);
    let v = read();
    let held = HELD.get() - before;
    (v, held.max(0) as usize, (MOST.get() - before) as usize)
}

fn varint(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    wire::write_varint(&mut out, n as i32);
    out
}

/// A packet of `n` entries that takes much more than its bytes.
type Packet = (&'static str, Id, fn(usize) -> Vec<u8>);

fn repeated(head: &[u8], n: usize, entry: &[u8], tail: &[u8]) -> Vec<u8> {
    [head, &varint(n), &entry.repeat(n), tail].concat()
}

/// A stone with the components `patch`.
fn stack(patch: &[u8]) -> Vec<u8> {
    [&[1, 1][..], patch].concat()
}

fn kind(k: Kind) -> Vec<u8> {
    varint(k.id() as usize)
}

const PACKETS: &[Packet] = &[
    ("empty slots", Id::ContainerSetContent, |n| {
        repeated(&[1, 0], n, &[0], &[0])
    }),
    ("stacks", Id::ContainerSetContent, |n| {
        repeated(&[1, 0], n, &[1, 1, 0, 0], &[0])
    }),
    ("components without a value", Id::ContainerSetSlot, |n| {
        let patch = repeated(&[], n, &kind(Kind::Unbreakable), &[]);
        // (The count of those removed comes before the components.)
        let at = varint(n).len();
        let patch = [&patch[..at], &[0], &patch[at..]].concat();
        [vec![1, 0, 0, 0], stack(&patch)].concat()
    }),
    ("bundles in bundles", Id::ContainerSetSlot, |n| {
        // The bytes of the innermost name are kept at every depth.
        let name = "x".repeat(n.min(30_000));
        let mut inner = kind(Kind::ItemModel);
        wire::write_string(&mut inner, &name);
        let mut patch = [vec![1, 0], inner].concat();
        for _ in 0..60 {
            patch = [
                vec![1, 0],
                kind(Kind::BundleContents),
                vec![1],
                stack(&patch),
            ]
            .concat();
        }
        [vec![1, 0, 0, 0], stack(&patch)].concat()
    }),
    ("equipment", Id::SetEquipment, |n| {
        [vec![1], [0x80, 0].repeat(n), vec![0, 0]].concat()
    }),
    ("entity data", Id::SetEntityData, |n| {
        [vec![1], [0, 0, 0].repeat(n), vec![255]].concat()
    }),
    ("empty compounds", Id::SystemChat, |n| {
        let len = (n as i32).to_be_bytes();
        [&[9, 10][..], &len, &vec![0; n], &[0]].concat()
    }),
    ("compounds of one entry", Id::SystemChat, |n| {
        let len = (n as i32).to_be_bytes();
        let one = [1, 0, 1, b'a', 0, 0].repeat(n);
        [&[9, 10][..], &len, &one, &[0]].concat()
    }),
    ("names", Id::SystemChat, |n| {
        let mut o = vec![10];
        for i in 0..n {
            o.push(1);
            wire::write_u16(&mut o, 6);
            o.extend(format!("{i:06}").bytes());
            o.push(0);
        }
        [o, vec![0, 0]].concat()
    }),
    ("displays in displays", Id::PlaceGhostRecipe, |n| {
        // A stonecutter's, its input a composite of leftovers of leftovers.
        let pair = [9, 9, 0, 0, 9, 0, 0];
        repeated(&[1, 3, 10], n, &pair, &[0, 0])
    }),
    ("a set of items", Id::PlaceGhostRecipe, |n| {
        repeated(&[1, 3, 6], n + 1, &[], &[vec![0; n], vec![0, 0]].concat())
    }),
    ("recipes", Id::RecipeBookAdd, |n| {
        repeated(&[], n, &[0, 3, 0, 0, 0, 0, 0, 0, 0], &[0])
    }),
    ("commands", Id::Commands, |n| {
        repeated(&[], n, &[0, 0], &[0])
    }),
    ("tags", Id::UpdateTags, |n| {
        repeated(&[1, 1, b'a'], n, &[1, b'a', 0], &[])
    }),
    ("suggestions", Id::CommandSuggestions, |n| {
        repeated(&[0, 0, 0], n, &[0, 0], &[])
    }),
    ("removed entities", Id::RemoveEntities, |n| {
        repeated(&[], n, &[0], &[])
    }),
];

#[test]
fn packets_take_what_they_are_weighed_for() {
    for &(name, id, build) in PACKETS {
        for n in [1_000, 40_000] {
            let body = build(n);
            let (read, held, most) = held(|| Clientbound::decode_weighed(id.id(), &body));
            let (_, taken) = read.unwrap_or_else(|e| panic!("{name}: {e}"));
            let weight = body.len() + taken;
            println!(
                "{name} x{n}: {} bytes, weight {weight}, held {held}, most {most}",
                body.len()
            );
            assert!(held <= 2 * weight, "{name}: {held} held, weighed {weight}");
            assert!(most <= 3 * weight, "{name}: {most} held, weighed {weight}");
        }
    }
}

/// The sections of a chunk are weighed when they are read.
#[test]
fn sections_take_what_they_are_weighed_for() {
    use ruthenium_protocol::chunk::{Biomes, Sections};
    // Air in one biome, and in two.
    let one = vec![0; 8];
    let two = [vec![0; 6], vec![1, 2, 0, 1], vec![0; 8]].concat();
    for section in [one, two] {
        let bytes = section.repeat(50_000);
        let mut sections = Sections::from(bytes.clone());
        let (taken, held, _) = held(|| sections.read(6));
        assert!(
            matches!(&sections, Sections::Read { sections, error: None, .. } if sections.len() == 50_000)
        );
        assert!(held <= 2 * (bytes.len() + taken), "{held}, weighed {taken}");
    }
    let bytes = vec![0; 100_000];
    let mut biomes = Biomes::from(bytes.clone());
    let (taken, held, _) = held(|| biomes.read(6));
    assert!(held <= 2 * (bytes.len() + taken), "{held}, weighed {taken}");
}

/// However many entries a packet of the largest size has, reading it stops at the limit.
#[test]
fn a_packet_that_takes_too_much_is_refused() {
    for &(name, id, build) in PACKETS {
        // (Its bytes are limited by the length of a string, and read.)
        if name == "bundles in bundles" {
            continue;
        }
        let body = build(1_100_000);
        let (read, _, most) = held(|| Clientbound::decode_weighed(id.id(), &body).map(|_| ()));
        println!("{name}: {} bytes, most {most}", body.len());
        assert_eq!(read, Err(WireError::TooMuch), "{name}");
        assert!(most <= 3 * MAX_TAKEN, "{name}: {most}");
    }
}
