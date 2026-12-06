//! The enchanting table screen's book (`EnchantmentScreen`'s `tickBook`): how far it is
//! open and how far its pages have turned, ticked with the screen (`containerTick`).
//! Drawing reads [`EnchantBook`] through [`super::StationView`] and poses vanilla's
//! `BookModel` from it, between the last two ticks by the frame's partial tick.

use std::sync::atomic::{AtomicI64, Ordering};

use ruthenium_javamath::random::LegacyRandom;

use crate::item::Stack;

/// The book after the screen's last tick, and before it (`oFlip`, `oOpen`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EnchantBook {
    /// How far the pages have turned, in pages (`flip`), and where they are turning to
    /// (`flipT`) and how fast (`flipA`, at most a fifth of a page a tick).
    pub flip: f32,
    pub o_flip: f32,
    pub flip_t: f32,
    pub flip_a: f32,
    /// How far the book is open, 0 to 1 (`open`).
    pub open: f32,
    pub o_open: f32,
}

impl EnchantBook {
    /// How far open and how far turned, `partial` of the way from the last tick to
    /// this one (`extractBook`: `Mth.lerp` of each).
    pub fn at(&self, partial: f32) -> (f32, f32) {
        let lerp = |old: f32, now: f32| old + partial * (now - old);
        (lerp(self.o_open, self.open), lerp(self.o_flip, self.flip))
    }

    /// One tick (`tickBook`). When the item slot's stack `changed`, the pages are sent
    /// on to a new place, drawn by `random` until it is more than a page from where
    /// they are. The book opens while any offer has a cost (`offered`) and shuts while
    /// none has, a fifth of the way a tick; the pages turn towards their place, their
    /// speed easing towards four tenths of the way there and never past a fifth of a
    /// page.
    pub fn tick(&mut self, changed: bool, offered: bool, random: &mut LegacyRandom) {
        if changed {
            loop {
                self.flip_t += (random.next_int(4) - random.next_int(4)) as f32;
                if !(self.flip <= self.flip_t + 1.0 && self.flip >= self.flip_t - 1.0) {
                    break;
                }
            }
        }
        self.o_flip = self.flip;
        self.o_open = self.open;
        self.open += if offered { 0.2 } else { -0.2 };
        self.open = self.open.clamp(0.0, 1.0);
        let towards = ((self.flip_t - self.flip) * 0.4).clamp(-0.2, 0.2);
        self.flip_a += (towards - self.flip_a) * 0.9;
        self.flip += self.flip_a;
    }
}

/// What the screen keeps for its book: its own random (`RandomSource.create()`), the
/// stack it last saw in the item slot (`last`), and the book.
#[derive(Debug)]
pub(super) struct ScreenBook {
    random: LegacyRandom,
    last: Stack,
    pub(super) book: EnchantBook,
}

impl Default for ScreenBook {
    /// As a new screen has it: shut, on its first page, with a random of a seed of its
    /// own (`RandomSupport.generateUniqueSeed`: the seed does not matter, only that
    /// screens differ).
    fn default() -> ScreenBook {
        ScreenBook::with_seed(unique_seed())
    }
}

impl ScreenBook {
    pub(super) fn with_seed(seed: i64) -> ScreenBook {
        ScreenBook {
            random: LegacyRandom::new(seed),
            last: Stack::default(),
            book: EnchantBook::default(),
        }
    }

    /// `tickBook` with the item slot's stack now and whether an offer has a cost: the
    /// stack has changed unless it `matches` the one last seen.
    pub(super) fn tick(&mut self, slot: &Stack, offered: bool) {
        let changed = !slot.matches(&self.last);
        if changed {
            self.last = slot.clone();
        }
        self.book.tick(changed, offered, &mut self.random);
    }
}

/// `RandomSupport.generateUniqueSeed`: a number stepped on by a large odd one each
/// time, mixed with the clock.
fn unique_seed() -> i64 {
    static UNIQUIFIER: AtomicI64 = AtomicI64::new(8_682_522_807_148_012);
    let step = |x: i64| x.wrapping_mul(1_181_783_497_276_652_981);
    let next = UNIQUIFIER
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |x| Some(step(x)))
        .map_or(0, step);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64);
    next ^ nanos
}

#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod golden;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every case of vanilla's own `tickBook` (`BookGolden`), tick by tick, to the bit:
    /// the same random from the same seed, the same changes of the slot and the offers.
    #[test]
    fn ticks_as_vanillas_screen() {
        let mut turned = 0;
        for (seed, ticks) in golden::TICKS {
            let mut random = LegacyRandom::new(*seed);
            let mut book = EnchantBook::default();
            for (t, (changed, offered, want)) in ticks.iter().enumerate() {
                book.tick(*changed, *offered, &mut random);
                let got = [
                    book.flip,
                    book.o_flip,
                    book.flip_t,
                    book.flip_a,
                    book.open,
                    book.o_open,
                ];
                assert_eq!(
                    got.map(f32::to_bits),
                    want.map(f32::to_bits),
                    "seed {seed}, tick {t}: {got:?} against {want:?}"
                );
                turned += usize::from(*changed);
            }
        }
        // (The cases do turn pages, and often.)
        assert!(turned > 40, "{turned}");
    }

    #[test]
    fn a_new_stack_sends_the_pages_more_than_a_page_away() {
        let mut screen = ScreenBook::with_seed(5);
        let mut one = Stack::default();
        (one.item, one.count) = (1, 1);
        let mut stack = one.clone();
        for n in 1..40 {
            let before = screen.book;
            stack = one.copy_with_count(n);
            screen.tick(&stack, true);
            assert!((screen.book.flip_t - before.flip).abs() > 1.0, "{n}");
        }
        // The same stack, or one just like it, leaves the target where it is.
        let target = screen.book.flip_t;
        screen.tick(&stack, true);
        screen.tick(&stack.copy(), true);
        assert_eq!(screen.book.flip_t, target);
    }

    #[test]
    fn the_book_opens_with_offers_and_shuts_without() {
        let mut screen = ScreenBook::with_seed(0);
        let empty = Stack::default();
        for _ in 0..3 {
            screen.tick(&empty, true);
        }
        assert_eq!(screen.book.at(1.0).0, screen.book.open);
        assert!((screen.book.open - 0.6).abs() < 1e-6);
        assert!((screen.book.at(0.5).0 - 0.5).abs() < 1e-6);
        for _ in 0..10 {
            screen.tick(&empty, false);
        }
        assert_eq!(screen.book.open, 0.0);
        // An empty slot never changed: the pages never moved.
        assert_eq!(screen.book.flip, 0.0);
    }
}
