//! The downloaded program installing itself (PLAN Stage 6): started with no arguments
//! from anywhere but its place, a release build (feature `self-install`) offers to put
//! itself there, then carries on in the same window. The place, per user and without
//! admin rights:
//!
//! - Linux: `~/.local/share/ruthenium/bin/ruthenium`, next to the data
//! - Windows: `%LOCALAPPDATA%\Programs\Ruthenium\ruthenium.exe`
//! - macOS: `/Applications/Ruthenium.app` if it can be written, else
//!   `~/Applications/Ruthenium.app`
//!
//! From the Downloads folder the file moves (nothing is left there); from anywhere else it
//! is copied unless the player asks for the original to go. On macOS it is always a copy:
//! a downloaded app runs from a read-only mirror, and touching Downloads asks for
//! permission. The copy's signature is checked against the running one's before the
//! browser's quarantine comes off it.
//!
//! Where the same version or a newer one is installed, that one opens instead and nothing
//! shows.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ruthenium_prepare::discover::Env;

pub mod shortcuts;
pub mod uninstall;

pub use shortcuts::{Places, Wanted};

/// This program's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Paths a later start removes, one a line, in the installed program's folder (Windows
/// can't remove a running program's file).
const LEFTOVERS: &str = "ruthenium.leftovers";

/// What installing would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The running program: its file, or on macOS its `.app` folder.
    pub from: PathBuf,
    /// Where it goes.
    pub to: PathBuf,
    /// Started from the Downloads folder: it moves there rather than being copied.
    pub in_downloads: bool,
    /// What is installed there now, if anything: older than this one.
    pub older: Option<Older>,
    /// Development (`--screen install`): shows the screens, installs nothing.
    pub preview: bool,
    /// Where its shortcuts go.
    pub places: Places,
}

/// An older version found where this one goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Older {
    Version(String),
    /// A program there that didn't say its version.
    Unknown,
}

/// What a start does about installing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// Runs as it is: installed, or nowhere to install to.
    Run,
    /// Offers to install.
    Offer(Plan),
    /// The same version or a newer one is installed: it opens instead, and `remove`, the
    /// download, goes.
    OpenInstalled {
        installed: PathBuf,
        remove: Option<PathBuf>,
    },
}

/// How installing went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The installed program.
    pub at: PathBuf,
    /// The started file is gone, or goes at the next start.
    pub original_removed: bool,
}

/// Where Ruthenium is installed for this user.
pub fn place(env: &Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let system = Path::new("/Applications");
        return Some(if writable(system) {
            system.join("Ruthenium.app")
        } else {
            env.home.as_ref()?.join("Applications/Ruthenium.app")
        });
    }
    if cfg!(windows) {
        return Some(
            env.local_appdata
                .as_ref()?
                .join("Programs/Ruthenium/ruthenium.exe"),
        );
    }
    Some(ruthenium_prepare::default_data_dir(env)?.join("bin/ruthenium"))
}

/// The folder it goes in, as the screen says it (the home folder as `~` on Unix).
pub fn place_shown(to: &Path, env: &Env) -> String {
    let folder = to.parent().unwrap_or(to);
    if !cfg!(windows)
        && let Some(rest) = env.home.as_ref().and_then(|h| folder.strip_prefix(h).ok())
    {
        return Path::new("~").join(rest).display().to_string();
    }
    folder.display().to_string()
}

/// Whether a file can be made in `dir` (an admin's `/Applications`).
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".ruthenium-probe-{}", std::process::id()));
    let ok = std::fs::create_dir(&probe).is_ok();
    let _ = std::fs::remove_dir(&probe);
    ok
}

/// The running program, as installing sees it: on macOS the `.app` folder it is in.
fn running() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        let app = exe.parent()?.parent()?.parent()?;
        if app.extension().is_some_and(|e| e == "app") {
            return Some(app.to_owned());
        }
    }
    Some(exe)
}

/// The program file in what is installed at `to` (inside a `.app` folder on macOS).
pub fn program_in(to: &Path) -> PathBuf {
    if to.extension().is_some_and(|e| e == "app") {
        to.join("Contents/MacOS/ruthenium")
    } else {
        to.to_owned()
    }
}

/// Where the running program is installed, if that is where it runs from.
pub fn installed_at(env: &Env) -> Option<PathBuf> {
    let from = running()?;
    is_installed(&from, &place(env)?).then_some(from)
}

/// Windows: a program that isn't in its place loads no libraries from the folder it is in
/// (the Downloads folder, usually). The installed one's folder is its own.
pub fn guard_libraries() {
    if cfg!(windows) && installed_at(&Env::from_process()).is_none() {
        ruthenium_platform::system_libraries_only();
    }
}

/// Whether the program at `from` is an installed one, `to` being where it would go.
fn is_installed(from: &Path, to: &Path) -> bool {
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    // macOS: an app the player put in an Applications folder is installed.
    same(from, to)
        || from.extension().is_some_and(|e| e == "app")
            && from
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n == "Applications")
}

/// Decides what this start does (see the module docs). Only for a start with no
/// arguments of a build that installs itself.
pub fn check(env: &Env) -> Start {
    let (Some(from), Some(to)) = (running(), place(env)) else {
        return Start::Run;
    };
    let downloads = ruthenium_platform::downloads_folder();
    let installed = installed_version(&program_in(&to));
    let mut start = decide(&from, &to, downloads.as_deref(), installed, VERSION);
    if let Start::Offer(plan) = &mut start {
        plan.places = Places::new(env, &plan.to);
    }
    if start == Start::Run {
        clean_leftovers(to.parent().unwrap_or(&to));
    }
    start
}

/// What is installed, as far as a start needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Nothing,
    Version(String),
    Unknown,
}

/// `own`: this program's version.
fn decide(from: &Path, to: &Path, downloads: Option<&Path>, installed: Found, own: &str) -> Start {
    if is_installed(from, to) {
        return Start::Run;
    }
    let in_downloads = downloads.is_some_and(|d| {
        let d = d.canonicalize().unwrap_or_else(|_| d.to_owned());
        let at = from.canonicalize().unwrap_or_else(|_| from.to_owned());
        at.starts_with(d)
    });
    let older = match installed {
        Found::Nothing => None,
        Found::Unknown => Some(Older::Unknown),
        Found::Version(v) if newer(own, &v) => Some(Older::Version(v)),
        Found::Version(_) => {
            // (macOS never removes from Downloads: that asks for permission.)
            let remove = (in_downloads && !cfg!(target_os = "macos")).then(|| from.to_owned());
            return Start::OpenInstalled {
                installed: to.to_owned(),
                remove,
            };
        }
    };
    Start::Offer(Plan {
        from: from.to_owned(),
        to: to.to_owned(),
        in_downloads,
        older,
        preview: false,
        places: Places::default(),
    })
}

/// Whether version `a` is newer than `b` (dotted numbers; anything after a `-` or `+`
/// is left out).
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Whether the program at `exe` starts and says it is `version`.
pub fn says_version(exe: &Path, version: &str) -> bool {
    installed_version(exe) == Found::Version(version.to_owned())
}

/// Asks the program at `exe` its version (`ruthenium version`), waiting a few seconds
/// at most.
fn installed_version(exe: &Path) -> Found {
    if !exe.is_file() {
        return Found::Nothing;
    }
    let Ok(mut child) = Command::new(exe)
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Found::Unknown;
    };
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Found::Unknown;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut out);
    }
    out.lines()
        .find_map(|l| l.trim().strip_prefix("Ruthenium "))
        .map_or(Found::Unknown, |v| Found::Version(v.trim().to_owned()))
}

/// Installs as `plan` says, the original going too if `remove_original` (it always
/// does from Downloads, and never on macOS), with the `shortcuts` asked for. An update
/// keeps the shortcuts there are instead, made again for this version. A shortcut that
/// can't be made doesn't stop it.
pub fn install(plan: &Plan, remove_original: bool, shortcuts: Wanted) -> Result<Installed, String> {
    if plan.preview {
        return Err("a preview installs nothing".into());
    }
    let shown = |e: std::io::Error| format!("{}: {e}", plan.to.display());
    let original_removed = if cfg!(target_os = "macos") {
        ruthenium_platform::copy_program(&plan.from, &plan.to).map_err(shown)?;
        #[cfg(target_os = "macos")]
        if let Err(e) = ruthenium_platform::signed_like(&plan.from, &plan.to) {
            let _ = std::fs::remove_dir_all(&plan.to);
            return Err(e);
        }
        false
    } else if plan.in_downloads || remove_original {
        match ruthenium_platform::move_program(&plan.from, &plan.to).map_err(shown)? {
            ruthenium_platform::Moved::Renamed => true,
            // On another drive: the original goes after.
            ruthenium_platform::Moved::Copied => remove_later(&plan.from, &plan.to),
        }
    } else {
        ruthenium_platform::copy_program(&plan.from, &plan.to).map_err(shown)?;
        false
    };
    if let Err(e) = ruthenium_platform::clear_download_mark(&plan.to) {
        eprintln!("[ruthenium] install: the download mark stays: {e}");
    }
    let shortcuts = if plan.older.is_some() {
        plan.places.present()
    } else {
        shortcuts
    };
    for e in shortcuts::add(&plan.places, &program_in(&plan.to), shortcuts) {
        eprintln!("[ruthenium] install: {e}");
    }
    Ok(Installed {
        at: plan.to.clone(),
        original_removed,
    })
}

/// Removes `path` now (Unix), or notes it for the program installed at `to` to remove at
/// its next start (Windows won't remove a running program's file). Whether it is gone or
/// will be.
pub fn remove_later(path: &Path, to: &Path) -> bool {
    if cfg!(unix) {
        return std::fs::remove_file(path).is_ok();
    }
    let note = to.parent().unwrap_or(to).join(LEFTOVERS);
    let mut text = std::fs::read_to_string(&note).unwrap_or_default();
    text.push_str(&path.to_string_lossy());
    text.push('\n');
    std::fs::write(&note, text).is_ok()
}

/// Removes what an earlier start left for this one in `dir`; what still can't go stays
/// noted.
fn clean_leftovers(dir: &Path) {
    let note = dir.join(LEFTOVERS);
    let Ok(text) = std::fs::read_to_string(&note) else {
        return;
    };
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.is_empty())
        .filter(|l| {
            let gone = std::fs::remove_file(l);
            gone.is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound)
        })
        .collect();
    let _ = if kept.is_empty() {
        std::fs::remove_file(&note)
    } else {
        std::fs::write(&note, kept.join("\n") + "\n")
    };
}

/// Opens the program installed at `installed` and removes `remove` (the download) now or
/// at that program's next start.
pub fn open_installed(installed: &Path, remove: Option<&Path>) -> Result<(), String> {
    if let Some(path) = remove {
        remove_later(path, installed);
    }
    let started = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open").arg(installed).spawn()
    } else {
        Command::new(program_in(installed)).spawn()
    };
    started
        .map(drop)
        .map_err(|e| format!("{}: {e}", installed.display()))
}

/// Development (`--screen install`, `install-outside`, `install-update`): an offer to
/// show that installs nothing.
pub fn preview_plan(env: &Env, kind: &str) -> Plan {
    let to = place(env).unwrap_or_else(|| PathBuf::from("/nowhere/ruthenium"));
    Plan {
        from: PathBuf::from("/nowhere/ruthenium-download"),
        to,
        in_downloads: kind != "outside",
        older: (kind == "update").then(|| Older::Version("0.9.2".into())),
        preview: true,
        places: Places::default(),
    }
}

/// A file for tests to install, one of three, and its contents. On macOS it is one of the
/// system's programs: what is installed there has to be signed.
#[cfg(test)]
pub(crate) fn write_stand_in(at: &Path, which: usize) -> Vec<u8> {
    if cfg!(target_os = "macos") {
        let program = ["/usr/bin/true", "/usr/bin/false", "/bin/echo"][which];
        std::fs::copy(program, at).unwrap();
    } else {
        std::fs::write(at, ["v1", "v2", "v3"][which]).unwrap();
    }
    std::fs::read(at).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The version the decisions are made for.
    const OWN: &str = "1.2.0";

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("1.10.0", "1.9.3"));
        assert!(newer("1.0.1", "1.0"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("1.0.0-beta.2", "1.0.0"));
        assert!(!newer("0.9.9", "1.0.0"));
    }

    #[test]
    fn a_start_decides_by_where_it_runs_and_what_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("Downloads");
        let from = downloads.join("ruthenium");
        let to = dir.path().join("share/ruthenium/bin/ruthenium");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(&from, "this one").unwrap();
        let d = Some(downloads.as_path());

        // Already there.
        assert_eq!(decide(&to, &to, d, Found::Nothing, OWN), Start::Run);
        // Fresh, from Downloads and from elsewhere.
        let Start::Offer(plan) = decide(&from, &to, d, Found::Nothing, OWN) else {
            panic!()
        };
        assert!(plan.in_downloads && plan.older.is_none());
        let elsewhere = dir.path().join("ruthenium");
        let Start::Offer(plan) = decide(&elsewhere, &to, d, Found::Nothing, OWN) else {
            panic!()
        };
        assert!(!plan.in_downloads);
        // An older one there, or one that wouldn't say.
        let Start::Offer(plan) = decide(&from, &to, d, Found::Version("0.0.1".into()), OWN) else {
            panic!()
        };
        assert_eq!(plan.older, Some(Older::Version("0.0.1".into())));
        let Start::Offer(plan) = decide(&from, &to, d, Found::Unknown, OWN) else {
            panic!()
        };
        assert_eq!(plan.older, Some(Older::Unknown));
        // The same or newer: that one opens; the download goes (not on macOS).
        let same = decide(&from, &to, d, Found::Version(OWN.into()), OWN);
        assert_eq!(
            same,
            Start::OpenInstalled {
                installed: to.clone(),
                remove: (!cfg!(target_os = "macos")).then(|| from.clone()),
            }
        );
        let Start::OpenInstalled { remove, .. } =
            decide(&elsewhere, &to, d, Found::Version("99.0".into()), OWN)
        else {
            panic!()
        };
        assert_eq!(remove, None);
        // macOS: an app in an Applications folder is installed wherever that is.
        let app = dir.path().join("Applications/Ruthenium.app");
        assert_eq!(decide(&app, &to, d, Found::Nothing, OWN), Start::Run);
    }

    #[test]
    fn installing_from_downloads_moves_and_from_elsewhere_copies() {
        let dir = tempfile::tempdir().unwrap();
        let plan = |from: &Path, in_downloads| Plan {
            from: from.to_owned(),
            to: dir
                .path()
                .join("bin")
                .join(format!("ruthenium{}", std::env::consts::EXE_SUFFIX)),
            in_downloads,
            older: None,
            preview: false,
            places: Places::default(),
        };
        let from = dir.path().join("download");
        // On macOS the original always stays.
        let goes = !cfg!(target_os = "macos");
        let program = write_stand_in(&from, 0);
        let done = install(&plan(&from, true), false, Wanted::default()).unwrap();
        assert_eq!((done.original_removed, from.exists()), (goes, !goes));
        assert_eq!(std::fs::read(&done.at).unwrap(), program);

        let program = write_stand_in(&from, 1);
        let done = install(&plan(&from, false), false, Wanted::default()).unwrap();
        assert!(!done.original_removed && from.exists());
        assert_eq!(std::fs::read(&done.at).unwrap(), program);

        let program = write_stand_in(&from, 2);
        let done = install(&plan(&from, false), true, Wanted::default()).unwrap();
        assert_eq!((done.original_removed, from.exists()), (goes, !goes));
        assert_eq!(std::fs::read(&done.at).unwrap(), program);

        let mut preview = plan(&from, true);
        preview.preview = true;
        assert!(install(&preview, false, Wanted::default()).is_err());
    }

    /// An update makes again the shortcuts there are, and only those.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn an_update_keeps_the_shortcuts_there_are() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("download");
        std::fs::write(&from, "v2").unwrap();
        let menu = dir
            .path()
            .join("applications/dev.ruthenium.Ruthenium.desktop");
        std::fs::create_dir_all(menu.parent().unwrap()).unwrap();
        std::fs::write(
            &menu,
            "[Desktop Entry]\nExec=old\nStartupWMClass=dev.ruthenium.Ruthenium\n",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("Desktop")).unwrap();
        let plan = Plan {
            from,
            to: dir.path().join("bin/ruthenium"),
            in_downloads: true,
            older: Some(Older::Version("0.0.1".into())),
            preview: false,
            places: Places {
                menu: Some(menu.clone()),
                desktop: Some(dir.path().join("Desktop/Ruthenium.desktop")),
                icons: None,
                uninstall_entry: false,
            },
        };
        let everything = Wanted {
            menu: true,
            desktop: true,
        };
        install(&plan, false, everything).unwrap();
        let entry = std::fs::read_to_string(&menu).unwrap();
        assert!(
            entry.contains(&format!("Exec=\"{}\"", plan.to.display())),
            "{entry}"
        );
        assert!(!dir.path().join("Desktop/Ruthenium.desktop").exists());
    }

    #[test]
    fn leftovers_go_at_the_next_start_and_what_cannot_stays_noted() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("old-download");
        std::fs::write(&gone, "x").unwrap();
        let stays = dir.path().join("a-folder");
        std::fs::create_dir(&stays).unwrap();
        let note = dir.path().join(LEFTOVERS);
        std::fs::write(
            &note,
            format!(
                "{}\n{}\n{}\n",
                gone.display(),
                stays.display(),
                dir.path().join("never").display()
            ),
        )
        .unwrap();
        clean_leftovers(dir.path());
        assert!(!gone.exists());
        assert_eq!(
            std::fs::read_to_string(&note).unwrap(),
            format!("{}\n", stays.display())
        );
        std::fs::remove_dir(&stays).unwrap();
        std::fs::write(&note, format!("{}\n", stays.display())).unwrap();
        clean_leftovers(dir.path());
        assert!(!note.exists());
    }

    #[test]
    fn the_folder_shown_is_short() {
        let env = Env {
            home: Some(PathBuf::from("/home/player")),
            ..Env::default()
        };
        if cfg!(unix) {
            assert_eq!(
                place_shown(
                    Path::new("/home/player/.local/share/ruthenium/bin/ruthenium"),
                    &env
                ),
                "~/.local/share/ruthenium/bin"
            );
        }
    }
}
