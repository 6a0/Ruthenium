//! New versions of Ruthenium: finding one, checking it, and having it ready to install.
//!
//! The newest release on GitHub carries a signed [`List`]. [`check`] believes it only if
//! one of the keys built into this program signed it, it hasn't expired (someone holding
//! updates back can't do so for long), and it is no older than the newest list seen here
//! (an old one can't be shown again). [`stage`] downloads the build it names, checked by
//! size and SHA-256, and keeps the signed list beside it; [`staged`] checks both again
//! before anything is installed. Nothing here replaces the program.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

mod list;
#[cfg(test)]
mod tests;

pub use list::{Build, List, hex, new_key, newer, public_key, unhex};

/// Where the newest release's list is.
pub const LIST_URL: &str =
    "https://github.com/6a0/Ruthenium/releases/latest/download/update-list.txt";

/// Who may sign lists. A second key here lets the first be replaced: ship both, then sign
/// with the new one. Without any there are no updates ([`Source::release`]).
///
/// The first is the key releases sign with (the CI secret `RUTHENIUM_UPDATE_KEY`). The
/// second is a spare kept offline, for the day the first is lost or no longer trusted.
pub const KEYS: &[[u8; 32]] = &[
    [
        0x4b, 0xa9, 0x62, 0x70, 0x3a, 0xe7, 0xc8, 0xab, 0xfe, 0x22, 0x38, 0xac, 0x8a, 0x03, 0x01,
        0x42, 0xb0, 0xd9, 0x04, 0x69, 0xc8, 0x86, 0xfb, 0x14, 0xbf, 0x4f, 0xa3, 0xba, 0x27, 0xc2,
        0xae, 0x39,
    ],
    [
        0x57, 0x2e, 0x1c, 0x12, 0xb6, 0x81, 0xd7, 0x7d, 0x67, 0xd6, 0xd3, 0x93, 0xc6, 0xf5, 0x9f,
        0xa8, 0x0f, 0xc3, 0x28, 0xd0, 0x7d, 0xa4, 0xcc, 0xf3, 0x0a, 0x35, 0xda, 0x39, 0x76, 0x22,
        0x62, 0xbb,
    ],
];

/// Tries before giving up.
const TRIES: u32 = 3;

/// The staged build, and the signed list that names it.
const STAGED: &str = "ruthenium.new";
const STAGED_LIST: &str = "ruthenium.new.list";
/// The highest serial seen.
const SEEN: &str = "update-seen";

/// Where updates come from.
#[derive(Debug, Clone)]
pub struct Source {
    pub url: String,
    pub keys: Vec<[u8; 32]>,
    /// The wait before the second try, doubled for the one after.
    pub retry_wait: Duration,
}

impl Source {
    /// The releases on GitHub; none if this build knows no key.
    pub fn release() -> Option<Source> {
        (!KEYS.is_empty()).then(|| Source {
            url: LIST_URL.to_owned(),
            keys: KEYS.to_vec(),
            retry_wait: Duration::from_secs(2),
        })
    }

    /// Development: the list at `RUTHENIUM_UPDATE_URL`, signed with the key whose public
    /// half is `RUTHENIUM_UPDATE_PUBLIC_KEY` (hex).
    #[cfg(feature = "dev-source")]
    pub fn from_env() -> Option<Source> {
        let key = std::env::var("RUTHENIUM_UPDATE_PUBLIC_KEY").ok()?;
        Some(Source {
            url: std::env::var("RUTHENIUM_UPDATE_URL").ok()?,
            keys: vec![unhex(key.trim().as_bytes())?.try_into().ok()?],
            retry_wait: Duration::from_secs(2),
        })
    }
}

/// Whether addresses without a certificate will do: the tests' servers have none.
const PLAIN_HTTP: bool = cfg!(any(test, feature = "dev-source"));

#[derive(Debug)]
pub enum Error {
    /// The server can't be reached, or stopped answering.
    Network(String),
    /// No key of ours signed the list.
    Signature,
    /// Signed, but not a list this version reads.
    List(String),
    /// The list's time is over.
    Expired,
    /// Older than a list seen before.
    Rollback {
        serial: u64,
        seen: u64,
    },
    /// What came down is not the build the list names.
    Mismatch(String),
    Io {
        path: PathBuf,
        error: io::Error,
    },
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Network(e) => write!(f, "couldn't download it: {e}"),
            Error::Signature => f.write_str("the update list isn't signed by Ruthenium"),
            Error::List(e) => write!(f, "the update list can't be read: {e}"),
            Error::Expired => f.write_str("the update list has expired"),
            Error::Rollback { serial, seen } => {
                write!(f, "the update list is an old one ({serial}, seen {seen})")
            }
            Error::Mismatch(e) => write!(f, "the download is not the signed build: {e}"),
            Error::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Error::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for Error {}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + use<> {
    let path = path.to_owned();
    move |error| Error::Io { path, error }
}

/// A newer version there is a build of for this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    pub build: Build,
    /// The signed list as it came.
    list: Vec<u8>,
}

/// A build that is downloaded and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub file: PathBuf,
}

/// This computer, as lists name it: `linux-x86_64`, `windows-aarch64`, `macos-aarch64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Looks for a version newer than `own`. `state` is a folder that stays, where the newest
/// list seen is noted; `now` is in seconds since 1970.
pub fn check(
    source: &Source,
    state: &Path,
    own: &str,
    platform: &str,
    now: u64,
    cancel: &AtomicBool,
) -> Result<Option<Update>, Error> {
    let text = retried(source, cancel, || {
        let mut body = agent()
            .get(&source.url)
            .call()
            .map_err(|e| Error::Network(e.to_string()))?;
        body.body_mut()
            .with_config()
            .limit(list::MAX_BYTES)
            .read_to_vec()
            .map_err(|e| Error::Network(e.to_string()))
    })?;
    let list = List::verified(&text, &source.keys)?;
    if list.expires <= now {
        return Err(Error::Expired);
    }
    let seen = seen(state);
    if list.serial < seen {
        return Err(Error::Rollback {
            serial: list.serial,
            seen,
        });
    }
    if list.serial > seen {
        write_whole(&state.join(SEEN), format!("{}\n", list.serial).as_bytes())?;
    }
    Ok(update_in(&list, text, own, platform))
}

fn update_in(list: &List, text: Vec<u8>, own: &str, platform: &str) -> Option<Update> {
    if !newer(&list.version, own) {
        return None;
    }
    Some(Update {
        version: list.version.clone(),
        build: list.build(platform)?.clone(),
        list: text,
    })
}

fn seen(state: &Path) -> u64 {
    std::fs::read_to_string(state.join(SEEN))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// Downloads `update`'s build into `dir`, unless it is there whole. `got` counts bytes.
pub fn stage(
    source: &Source,
    update: &Update,
    dir: &Path,
    got: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<Staged, Error> {
    let file = dir.join(STAGED);
    std::fs::create_dir_all(dir).map_err(io_err(dir))?;
    if is_build(&file, &update.build)? {
        got.store(update.build.size, Ordering::Relaxed);
    } else {
        // The list goes first: what is staged is never taken for another version.
        unstage(dir);
        let partial = dir.join(format!("{STAGED}.partial"));
        let done = retried(source, cancel, || {
            got.store(0, Ordering::Relaxed);
            download(&update.build, &partial, got, cancel)
        })
        .and_then(|()| std::fs::rename(&partial, &file).map_err(io_err(&file)));
        if done.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        done?;
    }
    write_whole(&dir.join(STAGED_LIST), &update.list)?;
    Ok(Staged {
        version: update.version.clone(),
        file,
    })
}

/// What is staged in `dir` for a program of version `own`, checked again: the list's
/// signature, that no newer list was seen since, and every byte of the build. (A list that
/// has expired since is fine: what it names is still newer than `own`.) Anything else there
/// is removed.
pub fn staged(
    keys: &[[u8; 32]],
    state: &Path,
    dir: &Path,
    own: &str,
    platform: &str,
) -> Option<Staged> {
    let text = std::fs::read(dir.join(STAGED_LIST)).ok()?;
    let file = dir.join(STAGED);
    let good = List::verified(&text, keys)
        .ok()
        .filter(|l| l.serial >= seen(state))
        .and_then(|l| update_in(&l, text, own, platform))
        .filter(|u| is_build(&file, &u.build).unwrap_or(false));
    if good.is_none() {
        unstage(dir);
    }
    good.map(|u| Staged {
        version: u.version,
        file,
    })
}

/// Removes what is staged in `dir`.
pub fn unstage(dir: &Path) {
    for name in [STAGED_LIST, STAGED] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// Removes everything this crate puts in `dir`, half a download too (uninstalling).
pub fn clean(dir: &Path) {
    unstage(dir);
    for name in [STAGED_LIST, STAGED] {
        let _ = std::fs::remove_file(dir.join(format!("{name}.partial")));
    }
}

/// Whether `file` is `build`, whole.
fn is_build(file: &Path, build: &Build) -> Result<bool, Error> {
    let Ok(mut f) = std::fs::File::open(file) else {
        return Ok(false);
    };
    if f.metadata().map_err(io_err(file))?.len() != build.size {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match f.read(&mut buf).map_err(io_err(file))? {
            0 => return Ok(hex(&hash.finalize()) == build.sha256),
            n => hash.update(&buf[..n]),
        }
    }
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .https_only(!PLAIN_HTTP)
        .user_agent(concat!("Ruthenium/", env!("CARGO_PKG_VERSION")))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

/// Tries `f` again after a network error or a wrong download, a few times.
fn retried<T>(
    source: &Source,
    cancel: &AtomicBool,
    mut f: impl FnMut() -> Result<T, Error>,
) -> Result<T, Error> {
    let mut n = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        match f() {
            Err(Error::Network(_) | Error::Mismatch(_)) if n + 1 < TRIES => {
                let mut left = source.retry_wait * 2u32.pow(n);
                while !left.is_zero() && !cancel.load(Ordering::Relaxed) {
                    let step = left.min(Duration::from_millis(100));
                    std::thread::sleep(step);
                    left -= step;
                }
                n += 1;
            }
            done => return done,
        }
    }
}

/// One try at `build`, into `to`.
fn download(build: &Build, to: &Path, got: &AtomicU64, cancel: &AtomicBool) -> Result<(), Error> {
    let network = |e: &dyn fmt::Display| Error::Network(format!("{}: {e}", build.url));
    let response = agent().get(&build.url).call().map_err(|e| network(&e))?;
    // A server sending more than the build is wrong: one byte past it tells.
    let mut body = response
        .into_body()
        .into_with_config()
        .limit(build.size + 1)
        .reader();
    let mut out = std::fs::File::create(to).map_err(io_err(to))?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 << 10];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return Err(network(&e)),
        };
        size += n as u64;
        if size > build.size {
            return Err(Error::Mismatch(format!("more than {} bytes", build.size)));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(io_err(to))?;
        got.store(size, Ordering::Relaxed);
    }
    let actual = hex(&hash.finalize());
    if size != build.size || actual != build.sha256 {
        return Err(Error::Mismatch(format!("{size} bytes, SHA-256 {actual}")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(std::fs::Permissions::from_mode(0o755))
            .map_err(io_err(to))?;
    }
    // On the disk before it can take the program's place.
    out.sync_all().map_err(io_err(to))
}

/// Writes a small file so that it is there whole or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let write = || {
        let mut f = std::fs::File::create(&partial)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&partial, path)
    };
    write().map_err(io_err(path))
}
