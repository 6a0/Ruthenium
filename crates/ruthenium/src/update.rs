//! The installed program keeping itself up to date (PLAN Stage 6).
//!
//! [`Updater`] looks for a new version in the background and downloads it
//! (`ruthenium_update`), but not while the player is on a server: a game comes first. Once
//! one is ready the title screen offers a restart. [`Here::install`] puts it in the
//! program's place, on that button or, with Update on Restart, at the next start before
//! the window opens. A build only gets there if it starts and says it is the version it was
//! signed as, so one that can't run here never replaces one that does.
//!
//! - Linux and Windows: the build is the program's one file. It is kept beside the program
//!   and renamed into its place; Windows keeps the running one's file until a later start.
//! - macOS: the build is the zipped `.app`. It is kept in the data folder, unpacked with the
//!   system's `ditto` (which keeps the signature), must be signed by whoever signed the
//!   running one, and replaces the whole bundle.
//!
//! Only a build that installs itself, run from its place, does any of this.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruthenium_prepare::discover::Env;
use ruthenium_update::{Error, Source, Staged};

use crate::install::{self, Places};

/// After the start: the window and the sign-in come first.
const FIRST_CHECK: Duration = Duration::from_secs(3);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// After a check that failed (no network yet).
const CHECK_AGAIN: Duration = Duration::from_secs(15 * 60);

/// In the data folder: a version whose build didn't run here, not to be fetched again.
const REFUSED: &str = "update-refused";
/// In the data folder: an update was installed and hasn't started yet.
const INSTALLED: &str = "update-installed";

/// The installed program, and where its updates come from.
#[derive(Debug, Clone)]
pub struct Here {
    source: Source,
    /// The program's file, or on macOS its `.app` folder.
    program: PathBuf,
    /// The data folder.
    state: PathBuf,
    version: String,
}

fn source() -> Option<Source> {
    #[cfg(feature = "dev-offline")]
    if let Some(s) = Source::from_env() {
        return Some(s);
    }
    Source::release()
}

impl Here {
    /// The running program, if it is one that updates itself.
    pub fn find(env: &Env) -> Option<Here> {
        if !cfg!(feature = "self-install") {
            return None;
        }
        Some(Here {
            source: source()?,
            program: install::installed_at(env)?,
            state: ruthenium_prepare::default_data_dir(env)?,
            version: install::VERSION.to_owned(),
        })
    }

    /// Where a build waits: on the program's drive, so that it can be renamed into place.
    fn staging(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            // (Nothing of ours goes into Applications but the app.)
            return self.state.join("update");
        }
        self.program.parent().unwrap_or(&self.program).to_owned()
    }

    /// The first start after an update: the shortcuts there are, and Windows's list of
    /// installed apps, are made again for this version.
    pub fn finish(&self, env: &Env) {
        let mark = self.state.join(INSTALLED);
        if !mark.exists() {
            return;
        }
        let places = Places::new(env, &self.program);
        let program = install::program_in(&self.program);
        for e in install::shortcuts::add(&places, &program, places.present()) {
            eprintln!("[ruthenium] update: {e}");
        }
        let _ = std::fs::remove_file(mark);
    }

    fn staged(&self) -> Option<Staged> {
        ruthenium_update::staged(
            &self.source.keys,
            &self.state,
            &self.staging(),
            &self.version,
            &ruthenium_update::platform(),
        )
    }

    /// Puts the version that is ready, if one is, in this program's place: which. On an
    /// error this one is still there.
    pub fn install(&self) -> Result<Option<String>, String> {
        let Some(staged) = self.staged() else {
            return Ok(None);
        };
        let new = self.tried(&staged)?;
        let shown = |e: std::io::Error| format!("{}: {e}", self.program.display());
        if cfg!(target_os = "macos") {
            ruthenium_platform::copy_program(&new, &self.program).map_err(shown)?;
            let _ = std::fs::remove_dir_all(self.staging());
        } else {
            let aside = ruthenium_platform::replace_program(&new, &self.program).map_err(shown)?;
            if let Some(old) = aside {
                install::remove_later(&old, &self.program);
            }
            ruthenium_update::unstage(&self.staging());
        }
        if let Err(e) = std::fs::write(self.state.join(INSTALLED), &staged.version) {
            eprintln!("[ruthenium] update: the shortcuts stay as they are: {e}");
        }
        Ok(Some(staged.version))
    }

    /// The program in what is staged, once it has shown that it runs here. One that
    /// doesn't is removed and its version not fetched again.
    fn tried(&self, staged: &Staged) -> Result<PathBuf, String> {
        let tried = self.unpacked(staged).and_then(|new| {
            let program = install::program_in(&new);
            // More than once: a virus scanner can hold a new file for a while.
            for wait in [0, 500, 2000] {
                std::thread::sleep(Duration::from_millis(wait));
                if install::says_version(&program, &staged.version) {
                    return Ok(new);
                }
            }
            Err("it doesn't run on this computer".into())
        });
        tried.map_err(|e| {
            ruthenium_update::unstage(&self.staging());
            let _ = std::fs::write(self.state.join(REFUSED), &staged.version);
            format!("version {}: {e}", staged.version)
        })
    }

    #[cfg(not(target_os = "macos"))]
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    fn unpacked(&self, staged: &Staged) -> Result<PathBuf, String> {
        Ok(staged.file.clone())
    }

    /// The `.app` in the staged zip, signed as the running one is.
    #[cfg(target_os = "macos")]
    fn unpacked(&self, staged: &Staged) -> Result<PathBuf, String> {
        let folder = self.staging().join("unpacked");
        let _ = std::fs::remove_dir_all(&folder);
        let done = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .args([&staged.file, &folder])
            .output()
            .map_err(|e| format!("ditto: {e}"))?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("ditto: {}", said.trim()));
        }
        let app = folder.join("Ruthenium.app");
        ruthenium_platform::signed_like(&self.program, &app)?;
        Ok(app)
    }

    /// Starts the installed program, for this one to end.
    pub fn restart(&self) -> Result<(), String> {
        let started = if cfg!(target_os = "macos") {
            // (-n: without it, the one still closing would only come to the front.)
            Command::new("/usr/bin/open")
                .arg("-n")
                .arg(&self.program)
                .spawn()
        } else {
            Command::new(&self.program).spawn()
        };
        started
            .map(drop)
            .map_err(|e| format!("{}: {e}", self.program.display()))
    }

    /// Looks for a newer version and downloads it: the one that is ready then.
    fn fetch(&self, cancel: &AtomicBool) -> Result<Option<String>, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let platform = ruthenium_update::platform();
        let found = ruthenium_update::check(
            &self.source,
            &self.state,
            &self.version,
            &platform,
            now,
            cancel,
        );
        let staged = match found {
            Ok(Some(update)) if self.refused(&update.version) => None,
            Ok(Some(update)) => Some(ruthenium_update::stage(
                &self.source,
                &update,
                &self.staging(),
                &AtomicU64::new(0),
                cancel,
            )?),
            Ok(None) => None,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            // One downloaded before will do without the network.
            Err(e) => Some(self.staged().ok_or(e)?),
        };
        let Some(staged) = staged else {
            return Ok(None);
        };
        match self.tried(&staged) {
            Ok(_) => Ok(Some(staged.version)),
            Err(e) => {
                eprintln!("[ruthenium] update: {e}");
                Ok(None)
            }
        }
    }

    fn refused(&self, version: &str) -> bool {
        std::fs::read_to_string(self.state.join(REFUSED)).is_ok_and(|v| v.trim() == version)
    }
}

type Work = JoinHandle<Result<Option<String>, Error>>;

/// Finds and downloads updates while the program runs.
#[derive(Debug)]
pub struct Updater {
    here: Here,
    /// The thread at work, and what stops it.
    work: Option<(Arc<AtomicBool>, Work)>,
    next: Instant,
    /// A version is ready: nothing more to look for.
    ready: bool,
}

impl Updater {
    pub fn new(here: Here, now: Instant) -> Updater {
        Updater {
            here,
            work: None,
            next: now + FIRST_CHECK,
            ready: false,
        }
    }

    pub fn here(&self) -> &Here {
        &self.here
    }

    /// Every frame: starts a check when one is due, and stops it while the player is on a
    /// server (`playing`). Gives the new version once, when it is ready to install.
    pub fn tick(&mut self, playing: bool, now: Instant) -> Option<String> {
        if let Some((cancel, work)) = &self.work {
            if playing {
                cancel.store(true, Ordering::Relaxed);
            }
            if !work.is_finished() {
                return None;
            }
            let (_, work) = self.work.take()?;
            match work.join() {
                Ok(Ok(Some(version))) => {
                    self.ready = true;
                    return Some(version);
                }
                Ok(Ok(None)) => self.next = now + CHECK_EVERY,
                // Again as soon as the player is back.
                Ok(Err(Error::Cancelled)) => self.next = now,
                Ok(Err(e)) => {
                    eprintln!("[ruthenium] update: {e}");
                    self.next = now + CHECK_AGAIN;
                }
                Err(_) => self.next = now + CHECK_EVERY,
            }
        } else if !self.ready && !playing && now >= self.next {
            let cancel = Arc::new(AtomicBool::new(false));
            let (here, stop) = (self.here.clone(), cancel.clone());
            let spawned = std::thread::Builder::new()
                .name("update".into())
                .spawn(move || here.fetch(&stop));
            match spawned {
                Ok(work) => self.work = Some((cancel, work)),
                Err(_) => self.next = now + CHECK_AGAIN,
            }
        }
        None
    }
}

/// At a start, with Update on Restart (`on`): installs the version that is ready and
/// starts it. Whether it did, so that this one ends.
pub fn at_start(here: &Here, on: bool) -> bool {
    if !on {
        return false;
    }
    match here.install() {
        Ok(Some(version)) => {
            eprintln!("[ruthenium] updated to {version}");
            match here.restart() {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("[ruthenium] update: {e}");
                    false
                }
            }
        }
        Ok(None) => false,
        Err(e) => {
            eprintln!("[ruthenium] update: {e}");
            false
        }
    }
}

/// Once the window has closed for the title's Restart to Update: installs and starts again,
/// the old version if the new one couldn't be put in place.
pub fn on_request(here: &Here) -> Result<(), String> {
    match here.install() {
        Ok(Some(version)) => eprintln!("[ruthenium] updated to {version}"),
        Ok(None) => eprintln!("[ruthenium] update: nothing is ready any more"),
        Err(e) => eprintln!("[ruthenium] update: {e}"),
    }
    here.restart()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn here(dir: &Path, keys: Vec<[u8; 32]>) -> Here {
        Here {
            source: Source {
                // Nothing listens there.
                url: "https://127.0.0.1:9/list".into(),
                keys,
                retry_wait: Duration::ZERO,
            },
            program: dir.join("bin/ruthenium"),
            state: dir.join("data"),
            version: "1.0.0".into(),
        }
    }

    /// An installed 1.0.0, and `build` staged as `version`.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn staged(dir: &Path, version: &str, build: &str) -> Here {
        use ruthenium_update::{Build, List, hex, new_key};
        use std::os::unix::fs::PermissionsExt;
        let (key, public) = new_key().unwrap();
        let here = here(dir, vec![public]);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(&here.program, "the old one").unwrap();
        let file = dir.join("bin/ruthenium.new");
        std::fs::write(&file, build).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sha256 = {
            use sha2::{Digest, Sha256};
            hex(&Sha256::digest(build))
        };
        let list = List {
            serial: 1,
            expires: 1,
            version: version.into(),
            builds: vec![Build {
                platform: ruthenium_update::platform(),
                url: "https://example.com/ruthenium".into(),
                size: build.len() as u64,
                sha256,
            }],
        };
        let text = list.sign(&key).unwrap();
        std::fs::write(dir.join("bin/ruthenium.new.list"), text).unwrap();
        here
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_ready_version_takes_the_program_s_place() {
        let dir = tempfile::tempdir().unwrap();
        let build = "#!/bin/sh\necho Ruthenium 1.1.0\n";
        let here = staged(dir.path(), "1.1.0", build);
        // Without the network it is still offered.
        let go = AtomicBool::new(false);
        assert_eq!(here.fetch(&go).unwrap().as_deref(), Some("1.1.0"));
        assert_eq!(here.install(), Ok(Some("1.1.0".into())));
        assert_eq!(std::fs::read_to_string(&here.program).unwrap(), build);
        assert!(here.state.join(INSTALLED).exists());
        // Nothing is left beside it, and there is nothing more to install.
        assert_eq!(
            std::fs::read_dir(dir.path().join("bin")).unwrap().count(),
            1
        );
        assert_eq!(here.install(), Ok(None));
    }

    /// Its signature holds, but it doesn't run, or isn't the version it was signed as.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_build_that_does_not_run_never_replaces_one_that_does() {
        for build in ["not a program", "#!/bin/sh\necho Ruthenium 1.0.9\n"] {
            let dir = tempfile::tempdir().unwrap();
            let here = staged(dir.path(), "1.1.0", build);
            assert!(here.install().is_err());
            assert_eq!(
                std::fs::read_to_string(&here.program).unwrap(),
                "the old one"
            );
            assert!(here.refused("1.1.0") && !here.refused("1.1.1"));
            assert_eq!(here.install(), Ok(None), "gone");
        }
    }

    #[test]
    fn nothing_is_fetched_while_playing_and_a_ready_version_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut u = Updater::new(here(dir.path(), Vec::new()), now);
        let due = now + FIRST_CHECK;
        assert_eq!(u.tick(false, now), None);
        assert!(u.work.is_none(), "not yet");
        assert_eq!(u.tick(true, due), None);
        assert!(u.work.is_none(), "playing");
        assert_eq!(u.tick(false, due), None);
        assert!(u.work.is_some());

        let finish = |u: &mut Updater, with: fn(&AtomicBool) -> Result<Option<String>, Error>| {
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            u.work = Some((cancel, std::thread::spawn(move || with(&stop))));
        };
        let wait = |u: &mut Updater, playing| loop {
            let got = u.tick(playing, due);
            if u.work.is_none() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        // Joining a server stops it; it is due again at once.
        finish(&mut u, |stop| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(Error::Cancelled)
        });
        assert_eq!(wait(&mut u, true), None);
        assert_eq!(u.next, due);
        finish(&mut u, |_| Err(Error::Expired));
        assert_eq!(wait(&mut u, false), None);
        assert_eq!(u.next, due + CHECK_AGAIN);
        finish(&mut u, |_| Ok(None));
        assert_eq!(wait(&mut u, false), None);
        assert_eq!(u.next, due + CHECK_EVERY);
        finish(&mut u, |_| Ok(Some("1.1.0".into())));
        assert_eq!(wait(&mut u, false).as_deref(), Some("1.1.0"));
        assert_eq!(u.tick(false, due + CHECK_EVERY), None);
        assert!(u.work.is_none());
    }
}
