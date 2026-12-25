//! Moving the running program's own file, for installing from the downloads folder without
//! starting a second process: the window stays open while the file goes to its new place.
//! Also copying it (a macOS `.app` folder too), finding the Downloads folder, and taking off
//! the mark a browser leaves on what it downloaded.

use std::ffi::CStr;
use std::io;
use std::path::{Path, PathBuf};

/// How [`move_program`] put the file in its new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// The file itself moved; nothing is left at the old path.
    Renamed,
    /// The new place is on another drive, so it holds a copy. The running program still uses
    /// the old file, which Windows won't delete until it exits: remove it at a later start.
    Copied,
}

/// Moves a program's file (on macOS also its `.app` folder) to `to`, replacing a file that
/// is there, while the program may be running. The folders above `to` are created.
///
/// Afterwards use `to` for the program's own path: `std::env::current_exe` may still give
/// the old one. On an error the old file is untouched and `to` is as it was.
pub fn move_program(from: &Path, to: &Path) -> io::Result<Moved> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(Moved::Renamed),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_program(from, to)?;
            Ok(Moved::Copied)
        }
        Err(e) => Err(e),
    }
}

/// Copies a program's file, or on macOS its `.app` folder, to `to`, replacing what is
/// there; the original stays. The folders above `to` are created. The copy is made beside
/// `to` first, so `to` never holds half a program.
///
/// Permissions (so the executable bit) and links inside a folder are kept. So are the
/// browser's marks on a downloaded file on Windows and macOS: see [`clear_download_mark`].
pub fn copy_program(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = beside(to, ".partial");
    let _ = remove_any(&partial);
    let copied = copy_any(from, &partial).and_then(|()| replace(&partial, to));
    if copied.is_err() {
        let _ = remove_any(&partial);
    }
    copied
}

/// Puts the program's file `new` (on the same drive) in the place of `to`, which may be
/// running. Windows doesn't let a running program's file be replaced or removed, only
/// renamed: there the old one goes aside, and its path is given, to be removed once it has
/// stopped. On an error the old program is in its place.
pub fn replace_program(new: &Path, to: &Path) -> io::Result<Option<PathBuf>> {
    if !cfg!(windows) || !to.exists() {
        return std::fs::rename(new, to).map(|()| None);
    }
    let old = beside(to, ".old");
    let _ = remove_any(&old);
    std::fs::rename(to, &old)?;
    if let Err(e) = std::fs::rename(new, to) {
        let _ = std::fs::rename(&old, to);
        return Err(e);
    }
    Ok(Some(old))
}

/// `path` with `suffix` added to its name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_any(path: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// A file, a link or a whole folder.
fn copy_any(from: &Path, to: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_any(&entry.path(), &to.join(entry.file_name()))?;
        }
        std::fs::set_permissions(to, meta.permissions())
    } else if meta.file_type().is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        #[cfg(not(unix))]
        return std::fs::copy(from, to).map(drop);
    } else {
        std::fs::copy(from, to).map(drop)
    }
}

/// Puts `new` at `to`. A file is renamed over the old one; a folder can't be, so the old
/// one is moved aside first, and back if the new one can't go in.
fn replace(new: &Path, to: &Path) -> io::Result<()> {
    if !std::fs::symlink_metadata(to).is_ok_and(|m| m.is_dir()) {
        return std::fs::rename(new, to);
    }
    let old = beside(to, ".old");
    let _ = remove_any(&old);
    std::fs::rename(to, &old)?;
    if let Err(e) = std::fs::rename(new, to) {
        let _ = std::fs::rename(&old, to);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// The player's Downloads folder, as the system names it (`FOLDERID_Downloads`,
/// `XDG_DOWNLOAD_DIR`), else `Downloads` in their home folder.
pub fn downloads_folder() -> Option<PathBuf> {
    // SAFETY: SDL keeps the string it returns; it is copied at once. No SDL_Init needed.
    let named = unsafe {
        let p = sdl3_sys::filesystem::SDL_GetUserFolder(sdl3_sys::filesystem::SDL_FOLDER_DOWNLOADS);
        (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
    };
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    named
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os(home)?).join("Downloads")))
}

/// Takes off the mark a browser put on a downloaded program, which would otherwise warn
/// about it or (macOS) run it from a read-only place on every start: Windows's
/// `Zone.Identifier` stream, macOS's quarantine on every file of the bundle. Nothing to do
/// elsewhere. Only for a copy the player already chose to run.
pub fn clear_download_mark(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        match std::fs::remove_file(beside(path, ":Zone.Identifier")) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
    #[cfg(target_os = "macos")]
    {
        clear_quarantine(path)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn clear_quarantine(path: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and live through the call.
    let r = unsafe {
        libc::removexattr(
            c.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            libc::XATTR_NOFOLLOW,
        )
    };
    if r != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ENOATTR) {
            return Err(e);
        }
    }
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            clear_quarantine(&entry?.path())?;
        }
    }
    Ok(())
}

/// macOS: whether `copy` is validly signed by whoever signed `own` (its designated
/// requirement: the Team ID for a Developer ID build; for an ad hoc one, any valid
/// signature), as `codesign` checks it.
#[cfg(target_os = "macos")]
pub fn signed_like(own: &Path, copy: &Path) -> Result<(), String> {
    use std::process::Command;
    let shown = Command::new("/usr/bin/codesign")
        .args(["-d", "-r-"])
        .arg(own)
        .output()
        .map_err(|e| format!("codesign: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&shown.stdout),
        String::from_utf8_lossy(&shown.stderr)
    );
    let requirement = text
        .lines()
        .find_map(designated_requirement)
        .ok_or_else(|| format!("{} is not signed: {}", own.display(), text.trim()))?;
    let mut verify = Command::new("/usr/bin/codesign");
    verify.args(["--verify", "--deep", "--strict"]);
    if !is_ad_hoc_requirement(requirement) {
        verify.arg("-R").arg(format!("={requirement}"));
    }
    let checked = verify
        .arg(copy)
        .output()
        .map_err(|e| format!("codesign: {e}"))?;
    if checked.status.success() {
        Ok(())
    } else {
        Err(format!(
            "the copy's signature doesn't hold: {}",
            String::from_utf8_lossy(&checked.stderr).trim()
        ))
    }
}

#[cfg(any(target_os = "macos", test))]
fn designated_requirement(line: &str) -> Option<&str> {
    let line = line.trim();
    line.strip_prefix("# ")
        .unwrap_or(line)
        .strip_prefix("designated => ")
}

#[cfg(any(target_os = "macos", test))]
fn is_ad_hoc_requirement(requirement: &str) -> bool {
    requirement.trim_start().starts_with("cdhash ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    const ROLE: &str = "RUTHENIUM_RELOCATE_ROLE";
    const MOVE: &str = "RUTHENIUM_RELOCATE_MOVE";
    const TO: &str = "RUTHENIUM_RELOCATE_TO";
    const PROGRAM: &str = "RUTHENIUM_RELOCATE_PROGRAM";

    /// One test at a time: a program started by one thread holds, for a moment, the file
    /// another thread is writing, and Unix won't start a file open for writing.
    fn alone() -> MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This test program, started from `program`, running only `as_a_program`.
    fn start(program: &Path, role: &str) -> Command {
        let mut command = Command::new(program);
        command
            .args(["--exact", "relocate::tests::as_a_program", "--nocapture"])
            .env(ROLE, role);
        command
    }

    fn run(mut command: Command) -> String {
        let out = command.output().expect("the program starts");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{}: {text}", out.status);
        text
    }

    /// Not a test of its own: what the copies started by the tests below do.
    #[test]
    fn as_a_program() {
        match std::env::var(ROLE).as_deref() {
            Ok("move") => {
                let path = |name| PathBuf::from(std::env::var_os(name).expect(name));
                let (from, to, program) = (path(MOVE), path(TO), path(PROGRAM));
                assert_eq!(move_program(&from, &to).unwrap(), Moved::Renamed);
                assert!(!from.exists());
                // Still running, and the moved file starts while it does.
                assert!(run(start(&program, "hello")).contains("hello from the new place"));
                println!("carried on after the move");
            }
            Ok("replace") => {
                let path = |name| PathBuf::from(std::env::var_os(name).expect(name));
                let (new, own) = (path(MOVE), path(TO));
                let aside = replace_program(&new, &own).unwrap();
                assert_eq!(aside.is_some(), cfg!(windows));
                assert!(!new.exists());
                assert!(run(start(&own, "hello")).contains("hello from the new place"));
                println!("carried on after being replaced");
            }
            Ok("hello") => println!("hello from the new place"),
            _ => {}
        }
    }

    /// Copies this test program to `program`, and has it move `from` (itself, or a folder
    /// holding it) to `to`, where its path is then `moved`.
    fn moves_itself(program: &Path, from: &Path, to: &Path, moved: &Path) {
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), program).unwrap();
        let mut command = start(program, "move");
        command.env(MOVE, from).env(TO, to).env(PROGRAM, moved);
        assert!(run(command).contains("carried on after the move"));
        assert!(!program.exists());
        assert!(moved.exists());
    }

    /// `name` as a program's file name here.
    fn exe(name: &str) -> String {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    }

    #[test]
    fn a_running_program_moves_its_own_file() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Downloads").join(exe("download"));
        let to = dir.path().join("Programs/Ruthenium").join(exe("ruthenium"));
        moves_itself(&from, &from, &to, &to);
    }

    /// What an update does: the new version takes the running one's place.
    #[test]
    fn a_running_program_is_replaced() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join(exe("ruthenium"));
        let new = dir.path().join("ruthenium.new");
        for p in [&own, &new] {
            std::fs::copy(std::env::current_exe().unwrap(), p).unwrap();
        }
        let mut command = start(&own, "replace");
        command.env(MOVE, &new).env(TO, &own);
        assert!(run(command).contains("carried on after being replaced"));
        // Nothing to put there: the old one stays.
        assert!(replace_program(&new, &own).is_err());
        assert!(run(start(&own, "hello")).contains("hello from the new place"));
    }

    #[test]
    fn a_running_program_replaces_an_older_one() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Downloads").join(exe("download"));
        let to = dir.path().join("Programs").join(exe("ruthenium"));
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&to, "an older version").unwrap();
        moves_itself(&from, &from, &to, &to);
    }

    /// macOS: the whole `.app` moves. Windows can refuse to move a folder in use, and
    /// doesn't need to.
    #[cfg(unix)]
    #[test]
    fn a_running_program_moves_the_folder_it_is_in() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Downloads/Ruthenium.app");
        let to = dir.path().join("Applications/Ruthenium.app");
        let inside = "Contents/MacOS/ruthenium";
        moves_itself(&from.join(inside), &from, &to, &to.join(inside));
    }

    #[test]
    fn a_copy_for_another_drive_starts_and_leaves_no_partial_file() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join(exe("ruthenium"));
        std::fs::write(&to, "an older version").unwrap();
        copy_program(&std::env::current_exe().unwrap(), &to).unwrap();
        assert!(run(start(&to, "hello")).contains("hello from the new place"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// `/dev/shm` is a drive of its own on Linux.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_to_another_drive_copies() {
        use std::os::unix::fs::MetadataExt;
        let there = tempfile::tempdir().unwrap();
        let Ok(here) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        let drive = |dir: &Path| std::fs::metadata(dir).unwrap().dev();
        if drive(here.path()) == drive(there.path()) {
            return;
        }
        let (from, to) = (here.path().join("download"), there.path().join("ruthenium"));
        std::fs::write(&from, "a program").unwrap();
        assert_eq!(move_program(&from, &to).unwrap(), Moved::Copied);
        assert_eq!(std::fs::read(&to).unwrap(), b"a program");
        assert!(from.exists());
    }

    #[test]
    fn a_folder_is_copied_whole_and_replaces_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Downloads/Ruthenium.app");
        let to = dir.path().join("Applications/Ruthenium.app");
        std::fs::create_dir_all(from.join("Contents/MacOS")).unwrap();
        std::fs::write(from.join("Contents/MacOS/ruthenium"), "new").unwrap();
        std::fs::write(from.join("Contents/Info.plist"), "plist").unwrap();
        std::fs::create_dir_all(to.join("Contents/Old")).unwrap();
        std::fs::write(to.join("Contents/Old/gone"), "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let exe = from.join("Contents/MacOS/ruthenium");
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("MacOS/ruthenium", from.join("Contents/link")).unwrap();
        }
        copy_program(&from, &to).unwrap();
        assert_eq!(
            std::fs::read(to.join("Contents/MacOS/ruthenium")).unwrap(),
            b"new"
        );
        assert!(!to.join("Contents/Old").exists());
        assert!(from.join("Contents/Info.plist").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(to.join("Contents/MacOS/ruthenium"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
            assert_eq!(
                std::fs::read_link(to.join("Contents/link")).unwrap(),
                Path::new("MacOS/ruthenium")
            );
        }
        // Nothing left beside it.
        let names: Vec<_> = std::fs::read_dir(to.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["Ruthenium.app"]);
    }

    #[test]
    fn a_download_mark_comes_off_and_none_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join(exe("ruthenium"));
        std::fs::write(&program, "a program").unwrap();
        clear_download_mark(&program).unwrap();
        #[cfg(windows)]
        {
            let mark = beside(&program, ":Zone.Identifier");
            std::fs::write(&mark, "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
            assert!(std::fs::read(&mark).is_ok());
            clear_download_mark(&program).unwrap();
            assert!(std::fs::read(&mark).is_err());
            assert!(program.exists());
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;
            let inner = dir.path().join("Ruthenium.app/Contents");
            std::fs::create_dir_all(&inner).unwrap();
            let file = inner.join("Info.plist");
            std::fs::write(&file, "plist").unwrap();
            let marked = |p: &Path| {
                let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
                // SAFETY: NUL-terminated strings; no buffer asked for.
                unsafe {
                    libc::getxattr(
                        c.as_ptr(),
                        c"com.apple.quarantine".as_ptr(),
                        std::ptr::null_mut(),
                        0,
                        0,
                        libc::XATTR_NOFOLLOW,
                    ) >= 0
                }
            };
            for p in [&file, &inner] {
                let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
                let value = b"0083;00000000;Safari;";
                // SAFETY: as above; the value outlives the call.
                let r = unsafe {
                    libc::setxattr(
                        c.as_ptr(),
                        c"com.apple.quarantine".as_ptr(),
                        value.as_ptr().cast(),
                        value.len(),
                        0,
                        libc::XATTR_NOFOLLOW,
                    )
                };
                assert_eq!(r, 0);
                assert!(marked(p));
            }
            clear_download_mark(&dir.path().join("Ruthenium.app")).unwrap();
            assert!(!marked(&file) && !marked(&inner));
        }
    }

    #[test]
    fn there_is_a_downloads_folder() {
        assert!(downloads_folder().is_some_and(|d| d.is_absolute()));
    }

    /// The test program itself: signed by the linker on Apple silicon, ad hoc.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_is_signed_like_the_original_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let own = std::env::current_exe().unwrap();
        let copy = dir.path().join("copy");
        std::fs::copy(&own, &copy).unwrap();
        if let Err(e) = signed_like(&own, &own) {
            // An unsigned test program (Intel): nothing to compare.
            assert!(e.contains("is not signed"), "{e}");
            return;
        }
        signed_like(&own, &copy).unwrap();
        let mut bytes = std::fs::read(&copy).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xff;
        std::fs::write(&copy, bytes).unwrap();
        assert!(signed_like(&own, &copy).is_err());
    }

    #[test]
    fn only_a_cdhash_requirement_is_ad_hoc() {
        assert!(is_ad_hoc_requirement("cdhash H\"0123456789abcdef\""));
        assert!(!is_ad_hoc_requirement("anchor apple generic"));
        assert!(!is_ad_hoc_requirement(""));
    }

    #[test]
    fn an_implicit_requirement_is_read_too() {
        let ad_hoc = "# designated => cdhash H\"905b\" or cdhash H\"aee9\"";
        let req = designated_requirement(ad_hoc).unwrap();
        assert_eq!(req, "cdhash H\"905b\" or cdhash H\"aee9\"");
        assert!(is_ad_hoc_requirement(req));
        let signed = "designated => anchor apple";
        assert_eq!(designated_requirement(signed), Some("anchor apple"));
        assert_eq!(designated_requirement("Executable=/x"), None);
    }

    #[test]
    fn a_failed_move_leaves_the_installed_program_alone() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join(exe("ruthenium"));
        std::fs::write(&to, "installed").unwrap();
        assert!(move_program(&dir.path().join("gone"), &to).is_err());
        assert!(copy_program(&dir.path().join("gone"), &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"installed");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
