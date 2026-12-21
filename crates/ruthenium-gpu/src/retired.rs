//! What was let go of while a frame may still use it, kept until that frame has finished.

use std::collections::VecDeque;

/// Things to destroy, each with the newest frame there was when it was let go of. No later
/// frame uses it, so it can go once that one has finished.
#[derive(Debug)]
pub(crate) struct Retired<T> {
    /// Oldest first: frames only go up.
    held: VecDeque<(u64, T)>,
}

impl<T> Default for Retired<T> {
    fn default() -> Retired<T> {
        Retired {
            held: VecDeque::new(),
        }
    }
}

impl<T> Retired<T> {
    /// Takes in what frames up to `frame` may use.
    pub(crate) fn push(&mut self, frame: u64, thing: T) {
        debug_assert!(self.held.back().is_none_or(|(f, _)| *f <= frame));
        self.held.push_back((frame, thing));
    }

    /// One that no frame uses any more, once every frame up to `completed` has finished.
    pub(crate) fn pop(&mut self, completed: u64) -> Option<T> {
        self.held
            .pop_front_if(|(frame, _)| *frame <= completed)
            .map(|(_, thing)| thing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_goes_before_the_last_frame_that_may_use_it() {
        let mut r = Retired::default();
        r.push(0, 'a');
        r.push(7, 'b');
        r.push(7, 'c');
        r.push(8, 'd');
        // Let go of before there was a frame.
        assert_eq!((r.pop(0), r.pop(0)), (Some('a'), None));
        // Frame 7 is still drawing.
        assert_eq!(r.pop(6), None);
        assert_eq!((r.pop(7), r.pop(7), r.pop(7)), (Some('b'), Some('c'), None));
        // The device is idle: everything.
        assert_eq!((r.pop(u64::MAX), r.pop(u64::MAX)), (Some('d'), None));
    }
}
