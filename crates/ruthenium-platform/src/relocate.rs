//! Moving the running program's own file, for installing from the downloads folder without
//! starting a second process: the window stays open while the file goes to its new place.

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

/// Copies beside `to` first, so `to` never holds half a program.
fn copy_program(from: &Path, to: &Path) -> io::Result<()> {
    let mut partial = to.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    // Permissions, so the executable bit too, go with the contents.
    let copied = std::fs::copy(from, &partial).and_then(|_| std::fs::rename(&partial, to));
    if copied.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    copied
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
