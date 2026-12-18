//! The desktop's side of installing (PLAN Stage 6): Windows shortcuts and the entry in its
//! list of installed apps, the desktop folder, removing an installed program's folder once
//! it has stopped, and a plain question in the system's own dialog (so uninstalling works
//! even when the game itself can't start).
//!
//! The Windows calls are declared here, not taken from a bindings crate: a shell link
//! (`IShellLinkW` and `IPersistFile`, as Explorer makes them) and four registry calls.

use std::ffi::{CStr, CString, c_int};
use std::io;
use std::path::{Path, PathBuf};

/// The desktop folder (`FOLDERID_Desktop`, `XDG_DESKTOP_DIR`), if the system names one.
pub fn desktop_folder() -> Option<PathBuf> {
    // SAFETY: SDL keeps the string it returns; it is copied at once. No SDL_Init needed.
    let named = unsafe {
        let p = sdl3_sys::filesystem::SDL_GetUserFolder(sdl3_sys::filesystem::SDL_FOLDER_DESKTOP);
        (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
    };
    named.filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// Says `message` in the system's error dialog, with one button to close it. An error if
/// no dialog could show (no display). Works before the window and without one.
pub fn show_error(title: &str, message: &str) -> Result<(), String> {
    use sdl3_sys::messagebox::*;
    let text = |s: &str| CString::new(s).map_err(|e| e.to_string());
    let (title, message) = (text(title)?, text(message)?);
    // SAFETY: both strings are NUL-terminated and outlive the call; no parent window.
    let shown = unsafe {
        SDL_ShowSimpleMessageBox(
            SDL_MESSAGEBOX_ERROR,
            title.as_ptr(),
            message.as_ptr(),
            std::ptr::null_mut(),
        )
    };
    if shown {
        Ok(())
    } else {
        // SAFETY: SDL_GetError always returns a valid NUL-terminated string.
        Err(
            unsafe { std::ffi::CStr::from_ptr(sdl3_sys::error::SDL_GetError()) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// Asks `message` in the system's dialog with `buttons` left to right; `default` is the
/// one Enter presses, `cancel` the one Escape does. The button pressed, or `None` if the
/// dialog was closed; an error if no dialog could show (no display). Works before the
/// window and without one.
pub fn ask(
    title: &str,
    message: &str,
    buttons: &[&str],
    default: usize,
    cancel: usize,
) -> Result<Option<usize>, String> {
    use sdl3_sys::messagebox::*;
    let text = |s: &str| CString::new(s).map_err(|e| e.to_string());
    let (title, message) = (text(title)?, text(message)?);
    let labels = buttons
        .iter()
        .map(|b| text(b))
        .collect::<Result<Vec<_>, _>>()?;
    let data: Vec<SDL_MessageBoxButtonData> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let mut flags = 0;
            if i == default {
                flags |= SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT.0;
            }
            if i == cancel {
                flags |= SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT.0;
            }
            SDL_MessageBoxButtonData {
                flags: SDL_MessageBoxButtonFlags(flags),
                buttonID: i as c_int,
                text: label.as_ptr(),
            }
        })
        .collect();
    let dialog = SDL_MessageBoxData {
        flags: SDL_MessageBoxFlags(
            SDL_MESSAGEBOX_INFORMATION.0 | SDL_MESSAGEBOX_BUTTONS_LEFT_TO_RIGHT.0,
        ),
        window: std::ptr::null_mut(),
        title: title.as_ptr(),
        message: message.as_ptr(),
        numbuttons: data.len() as c_int,
        buttons: data.as_ptr(),
        colorScheme: std::ptr::null(),
    };
    let mut pressed: c_int = -1;
    // SAFETY: every pointer in `dialog` points into `title`, `message`, `labels` and
    // `data`, which outlive the call; SDL allows message boxes before SDL_Init.
    if !unsafe { SDL_ShowMessageBox(&dialog, &mut pressed) } {
        return Err(crate::Error::sdl("SDL_ShowMessageBox").to_string());
    }
    Ok(usize::try_from(pressed).ok().filter(|&i| i < buttons.len()))
}

/// A Windows shortcut (`.lnk`) to a program.
#[derive(Debug, Clone, Copy)]
pub struct Link<'a> {
    pub target: &'a Path,
    pub description: &'a str,
    /// An `.ico` file, its first icon.
    pub icon: &'a Path,
    pub working_dir: &'a Path,
}

/// A value in Windows's list of installed apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryValue<'a> {
    Text(&'a str),
    Number(u32),
}

/// The key under `HKEY_CURRENT_USER` that holds each app's uninstall entry.
#[cfg_attr(not(windows), allow(dead_code))]
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

#[cfg(not(windows))]
fn not_here() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "only on Windows")
}

/// Windows: writes the shortcut `at` (its folder made if needed).
pub fn write_link(at: &Path, link: &Link<'_>) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::write_link(at, link)
    }
    #[cfg(not(windows))]
    {
        let _ = (at, link);
        Err(not_here())
    }
}

/// Windows: the program the shortcut `at` opens.
pub fn link_target(at: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        win::link_target(at)
    }
    #[cfg(not(windows))]
    {
        let _ = at;
        Err(not_here())
    }
}

/// Windows: sets the uninstall entry `key` (made if needed) for this user to `values`.
pub fn set_uninstall_entry(key: &str, values: &[(&str, EntryValue<'_>)]) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::set_entry(&format!(r"{UNINSTALL}\{key}"), values)
    }
    #[cfg(not(windows))]
    {
        let _ = (key, values);
        Err(not_here())
    }
}

/// Windows: a text value of the uninstall entry `key`; `NotFound` without one.
pub fn uninstall_entry_text(key: &str, name: &str) -> io::Result<String> {
    #[cfg(windows)]
    {
        win::entry_text(&format!(r"{UNINSTALL}\{key}"), name)
    }
    #[cfg(not(windows))]
    {
        let _ = (key, name);
        Err(not_here())
    }
}

/// Windows: removes the uninstall entry `key`; none there is fine.
pub fn remove_uninstall_entry(key: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::remove_entry(&format!(r"{UNINSTALL}\{key}"))
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        Err(not_here())
    }
}

/// Removes the folder `dir` once this program has stopped, when it runs from there:
/// Windows won't remove a running program's file, so a hidden `cmd.exe` tries for half a
/// minute from the folder above it. Elsewhere it goes now. Its name must be plain (letters,
/// digits, `-`, `_`, `.`): it is all the command names.
pub fn remove_after_exit(dir: &Path) -> io::Result<()> {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && *n != "."
                && *n != ".."
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a plain folder name"))?;
    let parent = dir
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder above"))?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        // Each try waits a second (ping's pause; `timeout` needs a console). The folder
        // above is the command's own, so nothing holds the one going.
        Command::new(system.join(r"System32\cmd.exe"))
            .current_dir(parent)
            .raw_arg(format!(
                "/d /c for /l %i in (1,1,30) do @if exist \"{name}\" \
                 (rmdir /s /q \"{name}\" 2>nul & ping -n 2 127.0.0.1 >nul)"
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
    }
    #[cfg(not(windows))]
    {
        match std::fs::remove_dir_all(parent.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr;

    use super::{EntryValue, Link};

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    /// The COM GUIDs of the shell's own classes: `xxxxxxxx-0000-0000-C000-000000000046`.
    const fn com_guid(first: u32) -> Guid {
        Guid(first, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46])
    }

    const CLSID_SHELL_LINK: Guid = com_guid(0x0002_1401);
    const IID_ISHELL_LINK_W: Guid = com_guid(0x0002_14F9);
    const IID_IPERSIST_FILE: Guid = com_guid(0x0000_010B);
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const STGM_READ: u32 = 0;

    type Hkey = *mut c_void;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;
    const RRF_RT_REG_SZ: u32 = 0x2;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    fn hkey_current_user() -> Hkey {
        // HKEY_CURRENT_USER is (HKEY)(ULONG_PTR)(LONG)0x80000001: sign-extended.
        0x8000_0001_u32 as i32 as isize as Hkey
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *const c_void, co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            class: *const Guid,
            outer: *mut c_void,
            context: u32,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegCreateKeyExW(
            key: Hkey,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            access: u32,
            security: *const c_void,
            out: *mut Hkey,
            disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            key: Hkey,
            name: *const u16,
            reserved: u32,
            kind: u32,
            data: *const u8,
            len: u32,
        ) -> i32;
        fn RegGetValueW(
            key: Hkey,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            len: *mut u32,
        ) -> i32;
        fn RegDeleteTreeW(key: Hkey, sub_key: *const u16) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
    }

    type Method = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

    #[repr(C)]
    struct UnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    /// `IShellLinkW`, in its declared order.
    #[repr(C)]
    struct ShellLinkVtbl {
        unknown: UnknownVtbl,
        get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32,
        get_id_list: usize,
        set_id_list: usize,
        get_description: usize,
        set_description: Method,
        get_working_directory: usize,
        set_working_directory: Method,
        get_arguments: usize,
        set_arguments: Method,
        get_hotkey: usize,
        set_hotkey: usize,
        get_show_cmd: usize,
        set_show_cmd: usize,
        get_icon_location: usize,
        set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
        set_relative_path: usize,
        resolve: usize,
        set_path: Method,
    }

    /// `IPersistFile` (after `IPersist::GetClassID`).
    #[repr(C)]
    struct PersistFileVtbl {
        unknown: UnknownVtbl,
        get_class_id: usize,
        is_dirty: usize,
        load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
        save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
        save_completed: usize,
        get_cur_file: usize,
    }

    /// A COM object, released when dropped.
    struct Com<V> {
        this: *mut c_void,
        _vtbl: std::marker::PhantomData<V>,
    }

    impl<V> Com<V> {
        /// # Safety
        /// `this` is a live object whose interface's table is `V`.
        unsafe fn new(this: *mut c_void) -> Com<V> {
            Com {
                this,
                _vtbl: std::marker::PhantomData,
            }
        }

        fn vtbl(&self) -> &V {
            // SAFETY: a COM object starts with a pointer to its interface's table (new).
            unsafe { &**self.this.cast::<*const V>() }
        }
    }

    impl<V> Drop for Com<V> {
        fn drop(&mut self) {
            // SAFETY: every interface's table starts with IUnknown's.
            unsafe {
                let unknown = &**self.this.cast::<*const UnknownVtbl>();
                (unknown.release)(self.this);
            }
        }
    }

    /// COM on this thread for as long as it lives.
    struct Apartment(bool);

    impl Apartment {
        fn enter() -> io::Result<Apartment> {
            // SAFETY: plain call; balanced by Drop when it succeeded.
            let hr = unsafe {
                CoInitializeEx(
                    ptr::null(),
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                )
            };
            match hr {
                // Already in another kind of apartment: the shell link works in either.
                RPC_E_CHANGED_MODE => Ok(Apartment(false)),
                hr if hr >= 0 => Ok(Apartment(true)),
                hr => Err(hresult(hr)),
            }
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: CoInitializeEx succeeded on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn hresult(hr: i32) -> io::Error {
        // FACILITY_WIN32 carries a system error code.
        if (hr as u32) & 0xFFFF_0000 == 0x8007_0000 {
            io::Error::from_raw_os_error((hr as u32 & 0xFFFF) as i32)
        } else {
            io::Error::other(format!("HRESULT {:#010x}", hr as u32))
        }
    }

    fn check(hr: i32) -> io::Result<()> {
        if hr >= 0 { Ok(()) } else { Err(hresult(hr)) }
    }

    fn status(code: i32) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    }

    fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn shell_link() -> io::Result<Com<ShellLinkVtbl>> {
        let mut this = ptr::null_mut();
        // SAFETY: the GUIDs are the shell link class and its IShellLinkW interface.
        check(unsafe {
            CoCreateInstance(
                &CLSID_SHELL_LINK,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ISHELL_LINK_W,
                &mut this,
            )
        })?;
        // SAFETY: CoCreateInstance gave an IShellLinkW.
        Ok(unsafe { Com::new(this) })
    }

    fn persist_file(link: &Com<ShellLinkVtbl>) -> io::Result<Com<PersistFileVtbl>> {
        let mut this = ptr::null_mut();
        // SAFETY: a live object asked for an interface it has.
        check(unsafe {
            (link.vtbl().unknown.query_interface)(link.this, &IID_IPERSIST_FILE, &mut this)
        })?;
        // SAFETY: QueryInterface gave an IPersistFile.
        Ok(unsafe { Com::new(this) })
    }

    pub fn write_link(at: &Path, link: &Link<'_>) -> io::Result<()> {
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _apartment = Apartment::enter()?;
        let shell = shell_link()?;
        let v = shell.vtbl();
        // SAFETY: a live IShellLinkW, given NUL-terminated strings that outlive each call.
        unsafe {
            check((v.set_path)(shell.this, wide(link.target).as_ptr()))?;
            check((v.set_arguments)(shell.this, wide("").as_ptr()))?;
            check((v.set_description)(
                shell.this,
                wide(link.description).as_ptr(),
            ))?;
            check((v.set_working_directory)(
                shell.this,
                wide(link.working_dir).as_ptr(),
            ))?;
            check((v.set_icon_location)(
                shell.this,
                wide(link.icon).as_ptr(),
                0,
            ))?;
        }
        let file = persist_file(&shell)?;
        // SAFETY: a live IPersistFile; the path is NUL-terminated and outlives the call.
        check(unsafe { (file.vtbl().save)(file.this, wide(at).as_ptr(), 1) })
    }

    pub fn link_target(at: &Path) -> io::Result<PathBuf> {
        let _apartment = Apartment::enter()?;
        let shell = shell_link()?;
        let file = persist_file(&shell)?;
        // SAFETY: as in write_link.
        check(unsafe { (file.vtbl().load)(file.this, wide(at).as_ptr(), STGM_READ) })?;
        let mut path = vec![0u16; 32_768];
        // SAFETY: a live IShellLinkW and a buffer of the length given; no find data.
        check(unsafe {
            (shell.vtbl().get_path)(
                shell.this,
                path.as_mut_ptr(),
                path.len() as i32,
                ptr::null_mut(),
                0,
            )
        })?;
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        if len == 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "a link to no file"));
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&path[..len])))
    }

    pub fn set_entry(sub_key: &str, values: &[(&str, EntryValue<'_>)]) -> io::Result<()> {
        let mut key: Hkey = ptr::null_mut();
        // SAFETY: a NUL-terminated name; the key handle is written on success only.
        status(unsafe {
            RegCreateKeyExW(
                hkey_current_user(),
                wide(sub_key).as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_SET_VALUE,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        })?;
        let mut result = Ok(());
        for (name, value) in values {
            let name = wide(name);
            let set = match value {
                EntryValue::Text(text) => {
                    let text = wide(text);
                    // SAFETY: the data is the NUL-terminated text, its length in bytes.
                    unsafe {
                        RegSetValueExW(
                            key,
                            name.as_ptr(),
                            0,
                            REG_SZ,
                            text.as_ptr().cast(),
                            (text.len() * 2) as u32,
                        )
                    }
                }
                EntryValue::Number(n) => {
                    // SAFETY: four bytes of a u32 that outlives the call.
                    unsafe {
                        RegSetValueExW(
                            key,
                            name.as_ptr(),
                            0,
                            REG_DWORD,
                            std::ptr::from_ref(n).cast(),
                            4,
                        )
                    }
                }
            };
            result = result.and(status(set));
        }
        // SAFETY: the key opened above.
        unsafe { RegCloseKey(key) };
        result
    }

    pub fn entry_text(sub_key: &str, name: &str) -> io::Result<String> {
        let mut text = vec![0u16; 4096];
        let mut len = (text.len() * 2) as u32;
        // SAFETY: a buffer of `len` bytes; no type asked for.
        status(unsafe {
            RegGetValueW(
                hkey_current_user(),
                wide(sub_key).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut len,
            )
        })?;
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Ok(String::from_utf16_lossy(&text[..end]))
    }

    pub fn remove_entry(sub_key: &str) -> io::Result<()> {
        // SAFETY: a NUL-terminated name.
        match unsafe { RegDeleteTreeW(hkey_current_user(), wide(sub_key).as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            code => status(code),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_folder_is_removed_and_others_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Ruthenium");
        std::fs::create_dir(&program).unwrap();
        std::fs::write(program.join("ruthenium.exe"), "a program").unwrap();
        for odd in ["a b", "x&y", "..", "%TEMP%"] {
            assert!(remove_after_exit(&dir.path().join(odd)).is_err(), "{odd}");
        }
        remove_after_exit(&program).unwrap();
        // Windows: a moment later, from the hidden command.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while program.exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!program.exists());
        assert!(dir.path().exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_link_opens_its_program() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("ruthenium.exe");
        std::fs::write(&program, "a program").unwrap();
        let at = dir.path().join("menu").join("Ruthenium.lnk");
        write_link(
            &at,
            &Link {
                target: &program,
                description: "Ruthenium",
                icon: &dir.path().join("ruthenium.ico"),
                working_dir: dir.path(),
            },
        )
        .unwrap();
        assert_eq!(
            link_target(&at).unwrap().canonicalize().unwrap(),
            program.canonicalize().unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_uninstall_entry_is_set_and_removed() {
        let key = format!("Ruthenium-test-{}", std::process::id());
        set_uninstall_entry(
            &key,
            &[
                ("DisplayName", EntryValue::Text("Ruthenium test")),
                ("NoModify", EntryValue::Number(1)),
            ],
        )
        .unwrap();
        assert_eq!(
            uninstall_entry_text(&key, "DisplayName").unwrap(),
            "Ruthenium test"
        );
        remove_uninstall_entry(&key).unwrap();
        assert_eq!(
            uninstall_entry_text(&key, "DisplayName")
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        remove_uninstall_entry(&key).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn windows_things_are_refused_elsewhere() {
        let p = Path::new("x.lnk");
        let link = Link {
            target: p,
            description: "",
            icon: p,
            working_dir: p,
        };
        assert_eq!(
            write_link(p, &link).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(set_uninstall_entry("Ruthenium-test", &[]).is_err());
    }
}
