//! Ruthenium's platform layer: SDL3 with vanilla's hints, the game window and its Vulkan
//! surface, allocation-free event delivery, and precise sleeping for the frame limiter.
//!
//! Vanilla 26.3 also runs on SDL3, so key codes, IME and relative-mouse behaviour match it.
//! Everything here must be used from the main thread: SDL's video subsystem requires it.

mod clock;
mod cpu;
mod dialog;
mod event;
mod keyboard;
mod libraries;
mod memory;
mod relocate;
mod shell;
mod sleep;
mod window;

pub use clock::{
    ClockLocale, DateOrder, LocalDateTime, clock_locale, clock_locale_from_formats, local_now,
    nano_time,
};
pub use cpu::cpu_name;
pub use dialog::{Chosen, take_chosen_folder};
pub use event::{Event, take_dropped_files};
pub use keyboard::key_name;
pub use libraries::system_libraries_only;
pub use memory::{resident_bytes, system_ram_bytes, tune_allocator};
#[cfg(target_os = "macos")]
pub use relocate::signed_like;
pub use relocate::{
    Moved, clear_download_mark, copy_program, downloads_folder, move_program, replace_program,
};
pub use shell::{
    EntryValue, Link, ask, desktop_folder, link_target, remove_after_exit, remove_uninstall_entry,
    set_uninstall_entry, show_error, uninstall_entry_text, write_link,
};
pub use sleep::{Sleeper, next_deadline};
pub use window::{DEFAULT_SIZE, Platform, Window};

use std::ffi::{CStr, CString};
use std::fmt;
use std::path::Path;

/// The app's id (`SDL_SetAppMetadata`): the Wayland app id and X11 window class, and the
/// name of its desktop entry and icons.
pub const APP_ID: &CStr = c"dev.ruthenium.Ruthenium";

/// Lowers the calling background worker thread's scheduling priority so meshing,
/// visibility-graph, and GPU page-allocation threads do not preempt the main render
/// thread during frame recording and submission. Best-effort; errors are ignored.
pub fn lower_thread_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: `setpriority(PRIO_PROCESS, 0, 5)` on Linux only adjusts the calling thread's
    // nice value (NPTL per-thread nice) and never raises privileges.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
    }
    #[cfg(target_os = "macos")]
    // The class a thread is started with (`QOS_CLASS_DEFAULT`, sys/qos.h), a few steps
    // down in it: below the game's thread and the others that stay as they were started.
    // SAFETY: the call is about the calling thread alone.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_DEFAULT, -5);
    }
}

/// Opens a folder in the system's file manager (`Util.getPlatform().openPath`), through
/// SDL's URL opener with its `file://` URL.
pub fn open_folder(path: &Path) -> Result<(), String> {
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let url = CString::new(file_url(&path)).map_err(|e| e.to_string())?;
    // SAFETY: SDL_OpenURL takes a NUL-terminated string, and may be called before the
    // video subsystem starts.
    if unsafe { sdl3_sys::misc::SDL_OpenURL(url.as_ptr()) } {
        Ok(())
    } else {
        Err(Error::sdl("SDL_OpenURL").to_string())
    }
}

/// The `file://` URL of an absolute path: every byte but the unreserved ones and `/`
/// percent-encoded (on Windows, `\\` as `/` and the drive after a third slash).
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) {
        format!("/{}", text.replace('\\', "/"))
    } else {
        text.into_owned()
    };
    let mut url = String::from("file://");
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                url.push(char::from(b));
            }
            b':' if cfg!(windows) => url.push(':'),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// The call that loads Vulkan, as errors name it.
const VULKAN_LOAD: &str = "SDL_Vulkan_LoadLibrary";

/// An SDL call failed.
#[derive(Debug)]
pub struct Error {
    what: &'static str,
    detail: String,
}

impl Error {
    /// SDL found no Vulkan loader: the computer has no Vulkan driver.
    pub fn vulkan_missing(&self) -> bool {
        self.what == VULKAN_LOAD
    }

    /// Takes SDL's message for the call that just failed.
    fn sdl(what: &'static str) -> Self {
        // SAFETY: SDL_GetError always returns a valid NUL-terminated string (possibly empty).
        let detail = unsafe { CStr::from_ptr(sdl3_sys::error::SDL_GetError()) }
            .to_string_lossy()
            .into_owned();
        Error { what, detail }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{} failed", self.what)
        } else {
            write!(f, "{} failed: {}", self.what, self.detail)
        }
    }
}

impl std::error::Error for Error {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn folder_urls_are_percent_encoded() {
        assert_eq!(
            file_url(Path::new("/home/a b/.minecraft/resourcepacks")),
            "file:///home/a%20b/.minecraft/resourcepacks"
        );
        assert_eq!(file_url(Path::new("/x/é#?")), "file:///x/%C3%A9%23%3F");
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn only_a_failed_vulkan_load_reads_as_no_vulkan() {
        let e = |what| Error {
            what,
            detail: String::new(),
        };
        assert!(e(VULKAN_LOAD).vulkan_missing());
        assert!(!e("SDL_Init(VIDEO)").vulkan_missing());
    }
}
