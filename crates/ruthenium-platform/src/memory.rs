//! The process's own memory as the system counts it, and the machine's, for the Memory
//! module. Each reading is one or two system calls; read it now and then, not every
//! frame.

/// The bytes of this process that are in RAM now: its resident set (Linux's `VmRSS`, what
/// `ps -o rss` shows; Windows's working set; macOS's resident size). Shared pages it maps
/// (libraries, the GPU driver's mappings) count, as they do in those tools. `None` where
/// the system does not say.
pub fn resident_bytes() -> Option<u64> {
    resident()
}

/// Tunes glibc's allocator so that what a session frees goes back to the system. Left
/// as it is, glibc raises its mmap threshold each time a large block is freed, so a
/// join's big passing buffers (reloads, chunk data) land in up to 8 arenas a core and
/// stay there fragmented: six leave-and-join cycles with a server pack took the resident
/// set from 584 to 1291 MiB while the memory in use stayed at 115-130 MiB. With a fixed
/// 256 KiB mmap threshold, a 128 KiB trim threshold and 4 arenas, twelve cycles stayed
/// within 368-588 MiB (as jemalloc did; the threshold alone only slowed the growth).
/// Call it first in `main`, before any thread starts. Elsewhere (Windows, macOS, musl)
/// it does nothing.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only sets the allocator's parameters; it is called before any
    // other thread exists.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
}

/// The RAM the machine has, in bytes (SDL's count, in whole MiB); `None` where unknown.
pub fn system_ram_bytes() -> Option<u64> {
    // SAFETY: SDL_GetSystemRAM only asks the system; it needs no subsystem started.
    let mib = unsafe { sdl3_sys::cpuinfo::SDL_GetSystemRAM() };
    u64::try_from(mib).ok().filter(|m| *m > 0).map(|m| m << 20)
}

/// `/proc/self/statm`'s second field: resident pages (the count `VmRSS` is made of;
/// PSS would need `smaps_rollup`, which walks every mapping's pages).
#[cfg(target_os = "linux")]
fn resident() -> Option<u64> {
    use std::io::Read;
    let mut buf = [0u8; 128];
    let mut file = std::fs::File::open("/proc/self/statm").ok()?;
    let n = file.read(&mut buf).ok()?;
    let pages = statm_resident(std::str::from_utf8(&buf[..n]).ok()?)?;
    // SAFETY: sysconf only reads a system value.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(page).ok().map(|page| pages * page)
}

/// The resident pages of a `statm` line: `size resident shared text lib data dt`.
#[cfg(any(target_os = "linux", test))]
fn statm_resident(statm: &str) -> Option<u64> {
    statm.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// The working set (`PROCESS_MEMORY_COUNTERS.WorkingSetSize`, what Task Manager's
/// details call it), through kernel32's `K32GetProcessMemoryInfo`.
#[cfg(windows)]
fn resident() -> Option<u64> {
    counters().map(|c| c.working_set)
}

/// What Windows counts of a process's memory, in bytes.
#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
pub struct WindowsMemory {
    pub working_set: u64,
    pub peak_working_set: u64,
    /// What the process asked for and the system has to have room for, in RAM or not:
    /// without the shared pages (the game's jar, libraries) that the working set counts.
    pub committed: u64,
}

/// `resident_bytes` with the peak and the commit charge, for the benchmarks.
#[cfg(windows)]
pub fn counters() -> Option<WindowsMemory> {
    /// `PROCESS_MEMORY_COUNTERS`: `cb` and `PageFaultCount`, then eight sizes, first
    /// `PeakWorkingSetSize` and `WorkingSetSize`, seventh `PagefileUsage`.
    #[repr(C)]
    struct Counters {
        head: [u32; 2],
        sizes: [usize; 8],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            counters: *mut Counters,
            cb: u32,
        ) -> i32;
    }
    let size = std::mem::size_of::<Counters>() as u32;
    let mut counters = Counters {
        head: [size, 0],
        sizes: [0; 8],
    };
    // SAFETY: the pseudo handle of this process; the counters are as large as `cb` says.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0 && counters.head[0] == size).then(|| WindowsMemory {
        working_set: counters.sizes[1] as u64,
        peak_working_set: counters.sizes[0] as u64,
        committed: counters.sizes[6] as u64,
    })
}

/// `mach_task_basic_info.resident_size` (`task_info` with `MACH_TASK_BASIC_INFO`).
#[cfg(target_os = "macos")]
fn resident() -> Option<u64> {
    /// `MACH_TASK_BASIC_INFO`, and its size in `integer_t`s
    /// (`MACH_TASK_BASIC_INFO_COUNT`): three 64-bit sizes, two times of two words, the
    /// policy and the suspend count.
    const MACH_TASK_BASIC_INFO: u32 = 20;
    const COUNT: u32 = 12;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = [0i32; COUNT as usize];
    let mut count = COUNT;
    // SAFETY: this task's own port; `info` holds `count` integers.
    let result = unsafe {
        task_info(
            mach_task_self_,
            MACH_TASK_BASIC_INFO,
            info.as_mut_ptr(),
            &mut count,
        )
    };
    // `resident_size`: the second 64-bit size, words 2 and 3 (little-endian).
    (result == 0 && count >= 4)
        .then(|| u64::from(info[2] as u32) | (u64::from(info[3] as u32) << 32))
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn resident() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statm_gives_its_resident_pages() {
        assert_eq!(statm_resident("123456 7890 345 12 0 4567 0\n"), Some(7890));
        assert_eq!(statm_resident("123456"), None);
        assert_eq!(statm_resident(""), None);
    }

    /// What `ps` would show: the resident set, more than a MiB and less than the
    /// machine has; as `/proc/self/status` says it, within what a few allocations move.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_resident_set_is_the_systems() {
        let rss = resident_bytes().unwrap();
        let ram = system_ram_bytes().unwrap();
        assert!((1 << 20..ram).contains(&rss), "{rss} of {ram}");
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let kib: u64 = status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap();
        let diff = (kib << 10).abs_diff(rss);
        assert!(diff < 8 << 20, "{rss} against VmRSS {kib} KiB");
    }
}
