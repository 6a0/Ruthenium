//! The system's own folder picker (SDL's file dialogs: the portal or Zenity on Linux, the
//! shell's on Windows and macOS). The answer comes later, on whatever thread SDL calls back
//! on, and is kept until [`take_chosen_folder`] reads it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use sdl3_sys::dialog::SDL_ShowOpenFolderDialog;

use crate::{Error, Window};

/// What the folder picker gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    Folder(PathBuf),
    /// Closed without a choice.
    Cancelled,
    /// No picker could be shown (no portal or Zenity on Linux, say).
    Failed(String),
}

static CHOSEN: Mutex<Option<Chosen>> = Mutex::new(None);

impl Window {
    /// Opens the system's folder picker over this window, starting in `start` if given.
    /// It doesn't wait: [`take_chosen_folder`] has the answer once the player is done.
    pub fn choose_folder(&self, start: Option<&Path>) {
        let start = start.and_then(|p| CString::new(p.to_string_lossy().into_owned()).ok());
        // SAFETY: the window is live; SDL copies the start folder before returning; the
        // callback touches only the static above.
        unsafe {
            SDL_ShowOpenFolderDialog(
                Some(folder_chosen),
                std::ptr::null_mut(),
                self.raw(),
                start.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                false,
            );
        }
    }
}

/// The folder picker's answer, once, when it has come.
pub fn take_chosen_folder() -> Option<Chosen> {
    CHOSEN.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// SDL's callback: `list` is null on an error, empty when cancelled, else UTF-8 paths.
unsafe extern "C" fn folder_chosen(_: *mut c_void, list: *const *const c_char, _: c_int) {
    let chosen = if list.is_null() {
        Chosen::Failed(Error::sdl("SDL_ShowOpenFolderDialog").to_string())
    } else {
        // SAFETY: SDL passes a null-terminated array of NUL-terminated strings.
        let first = unsafe { *list };
        if first.is_null() {
            Chosen::Cancelled
        } else {
            // SAFETY: as above.
            Chosen::Folder(path(unsafe { CStr::from_ptr(first) }))
        }
    };
    *CHOSEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(chosen);
}

#[cfg(unix)]
fn path(s: &CStr) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(s.to_bytes()))
}

#[cfg(not(unix))]
fn path(s: &CStr) -> PathBuf {
    PathBuf::from(s.to_string_lossy().into_owned())
}
