//! Pooled GPU buffer ranges: the pages behind a [`RangePool`], for data with many small,
//! short-lived allocations (terrain meshes first). A range is named by a generational
//! handle, lives in one page (one `VkBuffer` with its own memory, made through the
//! allocator seam in `memory.rs`) and is taken back only when the last frame that drew it
//! and the last copy that wrote it have finished.
//!
//! The pool grows only within its budget and never on the path of a frame that needs the
//! room: when free space falls to the low watermark, the next page is created and bound
//! on a worker thread (`vkAllocateMemory` can take milliseconds) and adopted once it
//! exists. Empty pages are released with hysteresis. Ranges never move: nothing here
//! relocates or compacts.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ash::vk;

use crate::Error;
use crate::device::Gpu;
use crate::memory::{Buffer, MemoryUse};
use crate::pool::{PoolConfig, PoolError, PoolStats, RangeHandle, RangePool};
use crate::users::{Completed, Users};

/// How long after a page could not be created the next try waits: memory that has run out
/// is not back a frame later.
const PAGE_RETRY: Duration = Duration::from_secs(1);

/// A page as its worker thread hands it over.
struct NewPage(Result<Buffer, Error>);

// SAFETY: a buffer is Vulkan handles and, where its memory is host-visible, the address of
// a mapping nothing has used yet; both may move to another thread.
unsafe impl Send for NewPage {}

/// Work sent to the pool's persistent background worker.
enum PageTask {
    Alloc {
        size: u64,
        usage: vk::BufferUsageFlags,
        memory_use: MemoryUse,
    },
    Free(Buffer),
}

// SAFETY: buffers moved to `Free` have no live or retiring ranges (their GPU uses have all
// finished), and Vulkan handles may be destroyed on any thread.
unsafe impl Send for PageTask {}

/// Persistent background thread that allocates new pages and destroys empty pages off the
/// render thread, avoiding per-page OS thread spawns and render-thread `vkFreeMemory` stalls.
struct PageWorker {
    tx: Option<Sender<PageTask>>,
    rx: Receiver<NewPage>,
    handle: Option<JoinHandle<()>>,
}

impl PageWorker {
    fn start(gpu: Arc<Gpu>) -> Result<PageWorker, std::io::Error> {
        let (task_tx, task_rx) = mpsc::channel::<PageTask>();
        let (done_tx, done_rx) = mpsc::channel::<NewPage>();
        let handle = std::thread::Builder::new()
            .name("gpu-page".into())
            .spawn(move || {
                while let Ok(task) = task_rx.recv() {
                    match task {
                        PageTask::Alloc {
                            size,
                            usage,
                            memory_use,
                        } => {
                            let res = Buffer::new(&gpu, size, usage, memory_use);
                            if let Ok(buf) = &res
                                && !buf.memory.mapped.is_null()
                            {
                                // Pre-fault OS/GEM pages on the background worker so first
                                // CPU/GPU use on the render thread never hits page-fault stalls.
                                const PAGE: usize = 4096;
                                let len = usize::try_from(size).unwrap_or(0);
                                let mut off = 0usize;
                                while off < len {
                                    // SAFETY: `buf.memory.mapped` covers at least `size`
                                    // host-visible bytes and is exclusively owned here.
                                    unsafe {
                                        std::ptr::write_volatile(buf.memory.mapped.add(off), 0);
                                    }
                                    off += PAGE;
                                }
                            }
                            if done_tx.send(NewPage(res)).is_err() {
                                break;
                            }
                        }
                        PageTask::Free(buffer) => {
                            // SAFETY: `BufferPool::maintain` only sends pages with no live or
                            // retiring ranges, so every frame and copy using them has finished.
                            unsafe { buffer.destroy(&gpu) };
                        }
                    }
                }
            })?;
        Ok(PageWorker {
            tx: Some(task_tx),
            rx: done_rx,
            handle: Some(handle),
        })
    }
}

/// Gives `buffer` to the worker behind `tx` to destroy; back it comes if there is none.
fn hand_over(tx: Option<&Sender<PageTask>>, buffer: Buffer) -> Option<Buffer> {
    let Some(tx) = tx else {
        return Some(buffer);
    };
    match tx.send(PageTask::Free(buffer)) {
        Err(mpsc::SendError(PageTask::Free(buffer))) => Some(buffer),
        _ => None,
    }
}

/// Whether a page may be asked for, given when the last one could not be created.
fn may_ask(failed: Option<Instant>, now: impl FnOnce() -> Instant) -> bool {
    failed.is_none_or(|at| now().saturating_duration_since(at) >= PAGE_RETRY)
}

impl Drop for PageWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Where a live range is, as a draw or a copy needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PooledBuffer {
    pub buffer: vk::Buffer,
    /// The page's index: ranges of one page share a buffer binding.
    pub page: u32,
    /// Where the range starts in the buffer, and its size as requested.
    pub offset: u64,
    pub size: u64,
    /// The generation of its handle.
    pub generation: u32,
    /// Persistent CPU mapping at `offset` when allocated with [`BufferPool::new_direct`]
    /// on a unified-memory GPU; null otherwise.
    pub mapped: *mut u8,
}

/// See the module docs.
pub struct BufferPool {
    gpu: Arc<Gpu>,
    ranges: RangePool,
    /// The buffers of the pages, by page index.
    pages: Vec<Option<Buffer>>,
    usage: vk::BufferUsageFlags,
    memory_use: MemoryUse,
    /// Persistent worker for off-thread page allocation and destruction (started lazily).
    worker: Option<PageWorker>,
    /// True while an `Alloc` request is in flight on `worker`.
    pending: bool,
    /// Pages that could not be created (out of device memory).
    failed_pages: u32,
    /// When the last one could not be, until one was created since.
    page_failed_at: Option<Instant>,
}

impl std::fmt::Debug for BufferPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferPool")
            .field("stats", &self.ranges.stats())
            .finish_non_exhaustive()
    }
}

// SAFETY: Vulkan handles may move threads; all mutation goes through &mut self, and the
// mappings of the pages (if their memory has any) are never used.
unsafe impl Send for BufferPool {}

impl BufferPool {
    /// A pool of pages with `usage` (copies into them are always allowed), sized by
    /// `config`. It starts without a page: [`Self::grow_now`] makes the first one behind
    /// a loading screen, or [`Self::maintain`] has it made on a worker.
    pub fn new(gpu: Arc<Gpu>, config: PoolConfig, usage: vk::BufferUsageFlags) -> BufferPool {
        Self::with_memory(gpu, config, usage, MemoryUse::GpuOnly)
    }

    /// Like [`Self::new`], but on unified-memory GPUs allocates persistently mapped
    /// `DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT` pages so callers can write directly
    /// into [`PooledBuffer::mapped`] without staging copies. Falls back to `GpuOnly` on
    /// discrete GPUs.
    pub fn new_direct(
        gpu: Arc<Gpu>,
        config: PoolConfig,
        usage: vk::BufferUsageFlags,
    ) -> BufferPool {
        let memory_use = if gpu.caps().unified_memory {
            MemoryUse::Dynamic
        } else {
            MemoryUse::GpuOnly
        };
        Self::with_memory(gpu, config, usage, memory_use)
    }

    fn with_memory(
        gpu: Arc<Gpu>,
        config: PoolConfig,
        usage: vk::BufferUsageFlags,
        memory_use: MemoryUse,
    ) -> BufferPool {
        BufferPool {
            gpu,
            ranges: RangePool::new(config),
            pages: Vec::new(),
            usage: usage | vk::BufferUsageFlags::TRANSFER_DST,
            memory_use,
            worker: None,
            pending: false,
            failed_pages: 0,
            page_failed_at: None,
        }
    }

    /// Whether ranges in this pool are directly CPU-writable (`PooledBuffer::mapped` is non-null).
    pub fn is_direct(&self) -> bool {
        self.memory_use != MemoryUse::GpuOnly
    }

    /// Whether the pool owns any pages or has a page allocation currently in flight.
    pub fn is_active(&self) -> bool {
        self.pending || self.ranges.stats().pages > 0
    }

    fn ensure_worker(&mut self) -> Result<&mut PageWorker, std::io::Error> {
        if self.worker.is_none() {
            self.worker = Some(PageWorker::start(self.gpu.clone())?);
        }
        Ok(self.worker.as_mut().expect("just initialised"))
    }

    /// A range of `size` bytes at an offset that is a multiple of `align` (any multiple of
    /// the pool's granule: a vertex stride, say). [`PoolError::Growing`]: nothing fits
    /// now, but a page is on its way or will be after the next [`Self::maintain`]; try
    /// again in a later frame. [`PoolError::Full`]: nothing fits and the budget is used
    /// up; retire ranges, or do without.
    pub fn alloc(&mut self, size: u64, align: u64) -> Result<RangeHandle, PoolError> {
        self.ranges.alloc(size, align)
    }

    /// Like [`Self::alloc`], trying `preferred_page` first for spatial page affinity.
    pub fn alloc_preferred(
        &mut self,
        preferred_page: u32,
        size: u64,
        align: u64,
    ) -> Result<RangeHandle, PoolError> {
        self.ranges.alloc_preferred(preferred_page, size, align)
    }

    /// Configures a wall-clock idle threshold for releasing empty pages.
    pub fn set_release_after_time(&mut self, dur: Option<std::time::Duration>) {
        self.ranges.set_release_after_time(dur);
    }

    /// Changes the most bytes of pages the pool may hold, as
    /// [`RangePool::set_budget_bytes`] does: the pages it holds, and one on its way,
    /// are within any budget.
    pub fn set_budget(&mut self, bytes: u64) {
        self.ranges.set_budget_bytes(bytes);
    }

    /// Configures a minimum largest contiguous free interval before growing a new page.
    pub fn set_min_largest_free(&mut self, bytes: u64) {
        self.ranges.set_min_largest_free(bytes);
    }

    /// Highest-indexed sparse tail page eligible for gradual evacuation.
    pub fn sparse_tail_page(&self, max_live_bytes: u64) -> Option<u32> {
        self.ranges.sparse_tail_page(max_live_bytes)
    }

    /// Where the range of a handle is. `None` once the range was retired: a stale handle
    /// is gone, and never names the range that took its place.
    pub fn resolve(&self, handle: RangeHandle) -> Option<PooledBuffer> {
        let r = self.ranges.resolve(handle)?;
        let page = self.pages[r.page as usize]
            .as_ref()
            .expect("a live range is on a page the pool has");
        let mapped = if page.memory.mapped.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: `r.offset` lies within the page's mapped allocation.
            unsafe { page.memory.mapped.add(r.offset as usize) }
        };
        Some(PooledBuffer {
            buffer: page.raw,
            page: r.page,
            offset: r.offset,
            size: r.size,
            generation: r.generation,
            mapped,
        })
    }

    /// Ends the life of a range. Its bytes are handed out again only after `users` have
    /// all finished: name the last frame that may draw it and the upload batches that
    /// write it ([`crate::UploadRing::users_of`]), also ones not submitted yet. `false`
    /// for a stale handle.
    pub fn retire(&mut self, handle: RangeHandle, users: Users) -> bool {
        self.ranges.retire(handle, users)
    }

    /// Once per frame: takes back the retired ranges whose users have finished, adopts a
    /// page a worker has finished creating, has the next one created if free space is
    /// down to the low watermark (or an allocation failed for want of one), and releases
    /// an empty page that has waited long enough. After a page that could not be created
    /// it waits a moment before it asks for another.
    pub fn maintain(&mut self, completed: &Completed) {
        self.ranges.reclaim(completed);
        if self.pending
            && let Some(worker) = &self.worker
        {
            match worker.rx.try_recv() {
                Ok(NewPage(Ok(buffer))) => {
                    self.pending = false;
                    self.adopt(buffer);
                }
                Ok(NewPage(Err(e))) => {
                    self.pending = false;
                    self.page_failed(&e.to_string());
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = false;
                    self.worker = None;
                    self.page_failed("its thread panicked");
                }
            }
        }
        if !self.pending && self.ranges.wants_page() && may_ask(self.page_failed_at, Instant::now) {
            let size = self.ranges.config().page_bytes;
            let usage = self.usage;
            let memory_use = self.memory_use;
            match self.ensure_worker() {
                Ok(worker) => {
                    if let Some(tx) = &worker.tx
                        && tx
                            .send(PageTask::Alloc {
                                size,
                                usage,
                                memory_use,
                            })
                            .is_ok()
                    {
                        self.ranges.page_requested();
                        self.pending = true;
                    } else {
                        self.worker = None;
                        self.page_failed("page worker disconnected");
                    }
                }
                Err(e) => self.page_failed(&e.to_string()),
            }
        }
        if let Some(index) = self.ranges.take_empty_page()
            && let Some(buffer) = self.pages[index as usize].take()
        {
            let worker = self.ensure_worker().ok();
            // Without a worker (it could not be started, or has gone) it is destroyed here.
            if let Some(buffer) = hand_over(worker.and_then(|w| w.tx.as_ref()), buffer) {
                // SAFETY: the page has no live or retiring range, so every frame that drew
                // from it and every copy into it have finished (retire's contract).
                unsafe { buffer.destroy(&self.gpu) };
            }
        }
    }

    /// Creates a page on this thread, if the budget allows one and none is on its way.
    /// For a loading screen; while playing, [`Self::maintain`] grows the pool off the
    /// frame's path. Returns whether a page was added.
    pub fn grow_now(&mut self) -> Result<bool, Error> {
        let config = self.ranges.config();
        let reserved = self.ranges.stats().reserved_bytes;
        if self.pending || reserved + config.page_bytes > config.budget_bytes {
            return Ok(false);
        }
        let buffer = Buffer::new(&self.gpu, config.page_bytes, self.usage, self.memory_use)?;
        self.adopt(buffer);
        Ok(true)
    }

    fn adopt(&mut self, buffer: Buffer) {
        let index = self.ranges.add_page() as usize;
        if self.pages.len() <= index {
            self.pages.resize_with(index + 1, || None);
        }
        self.pages[index] = Some(buffer);
        self.page_failed_at = None;
    }

    fn page_failed(&mut self, why: &str) {
        if self.failed_pages == 0 {
            eprintln!("[gpu] a page of pooled buffer memory could not be created: {why}");
        }
        self.failed_pages += 1;
        self.page_failed_at = Some(Instant::now());
        self.ranges.page_failed();
    }

    /// Whether a page is being created on a worker now.
    pub fn growing(&self) -> bool {
        self.pending
    }

    pub fn reserved_bytes(&self) -> u64 {
        self.ranges.reserved_bytes()
    }

    pub fn stats(&self) -> PoolStats {
        self.ranges.stats()
    }
}

impl Drop for BufferPool {
    fn drop(&mut self) {
        // Stop the worker first so any in-flight `Alloc` or `Free` completes before we
        // destroy remaining pages (and before `Gpu` drops).
        if let Some(mut worker) = self.worker.take() {
            worker.tx.take();
            if let Some(h) = worker.handle.take() {
                let _ = h.join();
            }
            // SAFETY: any page produced by the worker was never handed out to the GPU.
            while let Ok(NewPage(res)) = worker.rx.try_recv() {
                if let Ok(buffer) = res {
                    unsafe { buffer.destroy(&self.gpu) };
                }
            }
        }
        // SAFETY: the owner drops the pool once the GPU is idle (after the frame loop and
        // the upload ring, which wait for their queues), so nothing uses the pages.
        unsafe {
            for buffer in self.pages.drain(..).flatten() {
                buffer.destroy(&self.gpu);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Allocation;
    use ash::vk::Handle;

    #[test]
    fn a_page_no_worker_takes_comes_back_to_be_destroyed() {
        let page = || Buffer {
            raw: vk::Buffer::from_raw(7),
            memory: Allocation::unbacked(),
        };
        // No worker could be started.
        assert_eq!(hand_over(None, page()).map(|b| b.raw.as_raw()), Some(7));
        // The worker has gone.
        let (tx, rx) = mpsc::channel();
        drop(rx);
        assert_eq!(
            hand_over(Some(&tx), page()).map(|b| b.raw.as_raw()),
            Some(7)
        );
        // It is there: the page is its to destroy.
        let (tx, rx) = mpsc::channel();
        assert!(hand_over(Some(&tx), page()).is_none());
        assert!(matches!(rx.try_recv(), Ok(PageTask::Free(b)) if b.raw.as_raw() == 7));
    }

    #[test]
    fn a_page_that_could_not_be_created_is_not_asked_for_again_at_once() {
        let failed = Instant::now();
        assert!(may_ask(None, || unreachable!("no clock without a failure")));
        assert!(!may_ask(Some(failed), || failed));
        assert!(!may_ask(Some(failed), || failed + PAGE_RETRY / 2));
        assert!(may_ask(Some(failed), || failed + PAGE_RETRY));
    }
}
