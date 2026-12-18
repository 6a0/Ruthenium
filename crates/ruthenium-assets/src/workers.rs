//! Rayon's threads, with room for how deep their work nests.
//!
//! A worker waiting for its half of a job takes another job meanwhile, on the same stack.
//! With several atlases being built at once that nests hundreds deep, which has filled
//! the 2 MiB a thread has by default (in an unoptimised build).

use std::sync::Once;

/// Each worker's stack. Only the pages it reaches take memory.
const STACK_BYTES: usize = 16 << 20;

/// Sets up rayon's threads. Everything here that hands them work calls this first; after
/// the first time it does nothing.
pub fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // It fails only if something used rayon before: its threads are there then, with
        // the default stacks, and still do the work.
        if let Err(e) = rayon::ThreadPoolBuilder::new()
            .stack_size(STACK_BYTES)
            .build_global()
        {
            eprintln!("[assets] the worker threads keep their default stacks: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    /// Uses about `bytes` of the stack.
    #[inline(never)]
    fn deep(bytes: usize) -> usize {
        let block = std::hint::black_box([1u8; 4096]);
        if bytes <= block.len() {
            return usize::from(block[0]);
        }
        deep(bytes - block.len()) + usize::from(std::hint::black_box(&block)[1])
    }

    /// A worker goes well past a default stack (a failure ends the whole test program).
    #[test]
    fn workers_have_deep_stacks() {
        super::prepare();
        let blocks = rayon::broadcast(|_| deep(6 << 20));
        assert!(blocks.iter().all(|&n| n == (6 << 20) / 4096));
    }
}
