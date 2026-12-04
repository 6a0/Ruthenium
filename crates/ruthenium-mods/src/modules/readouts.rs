//! Readouts of how the client and the server run and what they run with: the client's
//! memory, the server's ticks a second, and the resource packs in use. None of them is
//! about the world, so none hides when a server reduces the debug information (vanilla's
//! debug screen keeps its memory and tick lines then: `DebugEntryMemory.isAllowed`,
//! DebugEntryMemory.java:43-45, `DebugEntryTps.isAllowed`, DebugEntryTps.java:68-70).

/// The client's memory, as the system and the renderer count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryUse {
    /// The process's resident set, in bytes (what `ps -o rss` and Task Manager show).
    pub resident: u64,
    /// The machine's RAM, in bytes, where known.
    pub system: Option<u64>,
    /// The GPU memory Ruthenium has allocated itself, in bytes (its own buffers and
    /// images; not the swapchain's), when asked for.
    pub gpu: Option<u64>,
}

/// What the Memory module shows of the client's memory, while it is on: whether to read
/// the GPU's too. The client reads only then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryWanted {
    pub gpu: bool,
}
