//! Downloading the game files from Mojang, for a player whose launchers don't have them.
//!
//! Only for a player known to own the game: the client's setup signs in first, and only
//! then asks for a download ([`crate::job::Request::download`]). The files come from
//! Mojang's own servers, the ones every launcher uses, and land where an import puts them
//! ([`crate::import`]). Each is checked against its pinned SHA-1 and size (the asset index
//! against its pinned digest) before it is kept, so nothing but the pinned files is ever
//! there. A stopped download keeps every whole file, and the next one carries on.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::asset_index;
use crate::hash::sha1_file;
use crate::import::{self, Imported};
use crate::job::{Monitor, Stage};
use crate::version::GameVersion;

/// Mojang's list of versions.
pub const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
/// Where Mojang keeps the libraries, by Maven path.
pub const LIBRARIES: &str = "https://libraries.minecraft.net";
/// Mojang's list of Java runtimes, by platform and component (as the official launcher
/// reads it).
pub const RUNTIMES: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
/// Where Mojang keeps the asset files, by hash.
pub const RESOURCES: &str = "https://resources.download.minecraft.net";

/// Tries per file before the download stops.
const TRIES: u32 = 4;
/// Files downloaded at once.
const WORKERS: usize = 8;
/// A read that waits this long means the connection is gone.
const STALLED: Duration = Duration::from_secs(20);

/// Where the files come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The version list ([`MANIFEST`]); the version's own details, its jar, libraries and
    /// asset index are where that list says.
    pub manifest: String,
    /// Libraries by Maven path ([`LIBRARIES`]), for a pinned one the version's details
    /// no longer name (Mojang has republished them with a newer one since).
    pub libraries: String,
    /// Asset files by hash ([`RESOURCES`]).
    pub resources: String,
    /// The Java runtime list ([`RUNTIMES`]).
    pub runtimes: String,
    /// The wait before the second try of a file, doubled for each try after.
    pub retry_wait: Duration,
}

impl Source {
    pub fn mojang() -> Source {
        Source {
            manifest: MANIFEST.into(),
            libraries: LIBRARIES.into(),
            resources: RESOURCES.into(),
            runtimes: RUNTIMES.into(),
            retry_wait: Duration::from_secs(1),
        }
    }
}

#[derive(Debug)]
pub enum DownloadError {
    /// Mojang's servers can't be reached, or stopped answering, after a few tries.
    Network(String),
    /// What Mojang says about the version is not what this build pins.
    Metadata(String),
    /// A file came down different from its pinned hash, every try.
    Mismatch {
        url: String,
        expected: String,
        actual: String,
    },
    Io {
        path: PathBuf,
        error: io::Error,
    },
    /// The job was asked to stop.
    Cancelled,
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DownloadError::Network(e) => write!(f, "couldn't reach Mojang's servers: {e}"),
            DownloadError::Metadata(e) => write!(f, "Mojang's details of the version: {e}"),
            DownloadError::Mismatch {
                url,
                expected,
                actual,
            } => write!(f, "{url} came down as SHA-1 {actual}, expected {expected}"),
            DownloadError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            DownloadError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// What a download did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DownloadStats {
    pub downloaded: usize,
    /// Already there with the right hash.
    pub present: usize,
    /// Bytes downloaded (of the files kept).
    pub bytes: u64,
}

/// A file to have: from where, to where, and what it must be.
#[derive(Debug, Clone)]
pub(crate) struct Wanted {
    pub url: String,
    pub dst: PathBuf,
    pub sha1: String,
    pub size: u64,
    /// To be run (a runtime's programs): marked so on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub executable: bool,
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> DownloadError + use<> {
    let path = path.to_owned();
    move |error| DownloadError::Io { path, error }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const USER_AGENT: &str = concat!("Ruthenium/", env!("CARGO_PKG_VERSION"));

/// HTTPS with the platform's certificate verifier; a connection that stalls counts as gone.
pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(STALLED))
        .user_agent(USER_AGENT)
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

/// Waits `wait` doubled `n - 1` times (nothing for the first try), stopping early if asked.
fn back_off(source: &Source, n: u32, monitor: &Monitor) -> Result<(), DownloadError> {
    if n > 0 {
        let mut left = source.retry_wait * 2u32.pow(n - 1);
        while !left.is_zero() {
            if monitor.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let step = left.min(Duration::from_millis(100));
            std::thread::sleep(step);
            left -= step;
        }
    }
    if monitor.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    Ok(())
}

/// A small file (a list, the version's details, the asset index), tried a few times.
pub(crate) fn get_bytes(
    agent: &ureq::Agent,
    source: &Source,
    url: &str,
    monitor: &Monitor,
) -> Result<Vec<u8>, DownloadError> {
    let mut last = String::new();
    for n in 0..TRIES {
        back_off(source, n, monitor)?;
        match agent
            .get(url)
            .call()
            .and_then(|mut r| r.body_mut().read_to_vec())
        {
            Ok(bytes) => return Ok(bytes),
            Err(e) => last = format!("{url}: {e}"),
        }
    }
    Err(DownloadError::Network(last))
}

pub(crate) fn json(bytes: &[u8], what: &str) -> Result<Value, DownloadError> {
    serde_json::from_slice(bytes).map_err(|e| DownloadError::Metadata(format!("{what}: {e}")))
}

/// Why one try at a file failed.
enum Failed {
    Network(String),
    Mismatch(String),
}

/// Has `file` at its place: already there, or downloaded. True if it was downloaded.
/// Whether `file` is in place, whole and with the right hash.
fn is_present(file: &Wanted) -> Result<bool, DownloadError> {
    Ok(
        std::fs::metadata(&file.dst).is_ok_and(|m| m.is_file() && m.len() == file.size)
            && sha1_file(&file.dst).map_err(io_err(&file.dst))? == file.sha1,
    )
}

fn fetch(
    agent: &ureq::Agent,
    source: &Source,
    file: &Wanted,
    monitor: &Monitor,
) -> Result<bool, DownloadError> {
    if is_present(file)? {
        monitor.add(file.size as usize);
        mark_executable(file)?;
        return Ok(false);
    }
    if let Some(parent) = file.dst.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let mut partial = file.dst.clone().into_os_string();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let mut last = Failed::Network(String::new());
    for n in 0..TRIES {
        back_off(source, n, monitor)?;
        let mut counted = 0usize;
        let result = try_once(agent, file, &partial, monitor, &mut counted);
        match result {
            Ok(Ok(())) => {
                std::fs::rename(&partial, &file.dst).map_err(io_err(&file.dst))?;
                mark_executable(file)?;
                return Ok(true);
            }
            Ok(Err(failed)) => {
                monitor.take_back(counted);
                last = failed;
            }
            Err(e) => {
                monitor.take_back(counted);
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
        }
    }
    let _ = std::fs::remove_file(&partial);
    Err(match last {
        Failed::Network(e) => DownloadError::Network(e),
        Failed::Mismatch(actual) => DownloadError::Mismatch {
            url: file.url.clone(),
            expected: file.sha1.clone(),
            actual,
        },
    })
}

/// Lets `file` be run, if it is a program (Unix; elsewhere any file can be).
fn mark_executable(file: &Wanted) -> Result<(), DownloadError> {
    #[cfg(unix)]
    if file.executable {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(&file.dst).map_err(io_err(&file.dst))?;
        let mode = meta.permissions().mode();
        if mode & 0o111 != 0o111 {
            std::fs::set_permissions(&file.dst, std::fs::Permissions::from_mode(mode | 0o755))
                .map_err(io_err(&file.dst))?;
        }
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// One try at `file`, into `partial`, counting what comes in.
fn try_once(
    agent: &ureq::Agent,
    file: &Wanted,
    partial: &Path,
    monitor: &Monitor,
    counted: &mut usize,
) -> Result<Result<(), Failed>, DownloadError> {
    let network = |e: &dyn fmt::Display| Ok(Err(Failed::Network(format!("{}: {e}", file.url))));
    let response = match agent.get(&file.url).call() {
        Ok(r) => r,
        Err(e) => return network(&e),
    };
    // A server sending more than the file is wrong: read one byte past it at most.
    let mut body = response
        .into_body()
        .into_with_config()
        .limit(file.size + 1)
        .reader();
    let mut out = std::fs::File::create(partial).map_err(io_err(partial))?;
    let mut hasher = Sha1::new();
    let mut got = 0u64;
    let mut buf = vec![0u8; 64 << 10];
    loop {
        if monitor.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return network(&e),
        };
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(io_err(partial))?;
        got += n as u64;
        let fresh = (n as u64).min(file.size.saturating_sub(got - n as u64)) as usize;
        monitor.add(fresh);
        *counted += fresh;
    }
    out.flush().map_err(io_err(partial))?;
    drop(out);
    let actual = hex(&hasher.finalize());
    if got != file.size || actual != file.sha1 {
        return Ok(Err(Failed::Mismatch(actual)));
    }
    Ok(Ok(()))
}

/// What the version is, from Mojang: every file to have, the asset index's bytes first
/// (already checked against the pin).
fn plan(
    agent: &ureq::Agent,
    source: &Source,
    version: &GameVersion,
    imported: &Imported,
    monitor: &Monitor,
) -> Result<(Vec<u8>, Vec<Wanted>), DownloadError> {
    let bad = |what: String| DownloadError::Metadata(what);
    let manifest = json(
        &get_bytes(agent, source, &source.manifest, monitor)?,
        "the version list",
    )?;
    let entry = manifest["versions"]
        .as_array()
        .and_then(|v| v.iter().find(|e| e["id"] == version.id))
        .ok_or_else(|| bad(format!("{} is not in the version list", version.id)))?;
    let (Some(url), Some(sha1)) = (entry["url"].as_str(), entry["sha1"].as_str()) else {
        return Err(bad(format!("no address for {}", version.id)));
    };
    let details = get_bytes(agent, source, url, monitor)?;
    if hex(&Sha1::digest(&details)) != sha1 {
        return Err(bad("the details don't match the version list".into()));
    }
    let details = json(&details, "the version's details")?;

    let client = &details["downloads"]["client"];
    if client["sha1"] != version.client_jar.sha1 || client["size"] != version.client_jar.size {
        return Err(bad(format!(
            "its {} is not the one this build of Ruthenium plays",
            version.id
        )));
    }
    let mut files = vec![Wanted {
        url: client["url"]
            .as_str()
            .ok_or_else(|| bad("no address for the game".into()))?
            .to_owned(),
        dst: imported.client_jar.clone(),
        sha1: version.client_jar.sha1.into(),
        size: version.client_jar.size,
        executable: false,
    }];

    let artifacts: Vec<&Value> = details["libraries"]
        .as_array()
        .map(|l| l.iter().map(|l| &l["downloads"]["artifact"]).collect())
        .unwrap_or_default();
    let libraries = source.libraries.trim_end_matches('/');
    for lib in version.libraries {
        // 26.3's details were republished with a newer lwjgl-freetype than the one pinned;
        // the pinned one is still where Maven paths keep it.
        let url = artifacts
            .iter()
            .find(|a| a["path"] == lib.path && a["sha1"] == lib.sha1)
            .and_then(|a| a["url"].as_str())
            .map_or_else(|| format!("{libraries}/{}", lib.path), str::to_owned);
        files.push(Wanted {
            url,
            dst: imported.libraries.join(lib.rel_path()),
            sha1: lib.sha1.into(),
            size: lib.size,
            executable: false,
        });
    }

    let index = &details["assetIndex"];
    let (Some(url), Some(sha1)) = (index["url"].as_str(), index["sha1"].as_str()) else {
        return Err(bad("no asset index".into()));
    };
    if index["id"] != version.asset_index.id {
        return Err(bad(format!(
            "asset index {}, not {}",
            index["id"], version.asset_index.id
        )));
    }
    let index = get_bytes(agent, source, url, monitor)?;
    if hex(&Sha1::digest(&index)) != sha1 {
        return Err(bad("the asset index doesn't match the details".into()));
    }
    let entries = asset_index::verify(&index, &version.asset_index)
        .map_err(|e| bad(format!("the asset index: {e}")))?;
    let mut objects: Vec<(String, u64)> = entries.into_iter().map(|e| (e.hash, e.size)).collect();
    objects.sort();
    objects.dedup();
    let resources = source.resources.trim_end_matches('/');
    files.extend(objects.into_iter().map(|(hash, size)| Wanted {
        url: format!("{resources}/{}/{hash}", &hash[..2]),
        dst: import::object_path(&imported.assets, &hash),
        sha1: hash,
        size,
        executable: false,
    }));
    Ok((index, files))
}

/// Downloads the game files of `version` from `source` into `cache`, as an import would
/// have put them. Safe to re-run: files already there with the right hash are kept.
pub fn download(
    version: &GameVersion,
    cache: &Path,
    source: &Source,
    monitor: &Monitor,
) -> Result<(Imported, DownloadStats), DownloadError> {
    let imported = Imported::at(version, cache);
    let marker = imported.dir.join(import::MARKER);
    let _ = std::fs::remove_file(&marker);
    monitor.begin(Stage::Downloading, 0);
    let agent = agent();
    let (index, files) = plan(&agent, source, version, &imported, monitor)?;
    let index_path = imported.asset_index();
    if std::fs::read(&index_path).ok().as_deref() != Some(&index[..]) {
        if let Some(parent) = index_path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let tmp = index_path.with_extension("partial");
        std::fs::write(&tmp, &index).map_err(io_err(&tmp))?;
        std::fs::rename(&tmp, &index_path).map_err(io_err(&index_path))?;
    }

    // What is there already (from a launcher, or an earlier try) isn't counted as to come.
    let (present, missing) = split_present(&files, monitor)?;
    let mut stats = fetch_all(&agent, source, &missing, Stage::Downloading, monitor)?;
    stats.present += present;
    std::fs::write(&marker, imported.key()).map_err(io_err(&marker))?;
    Ok((imported, stats))
}

/// How many of `files` are in place with the right hash, and the others, checked a few
/// at once.
fn split_present(
    files: &[Wanted],
    monitor: &Monitor,
) -> Result<(usize, Vec<Wanted>), DownloadError> {
    let next = AtomicUsize::new(0);
    let missing: Mutex<Vec<(usize, Wanted)>> = Mutex::new(Vec::new());
    let failure: Mutex<Option<DownloadError>> = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..WORKERS {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    if monitor.is_cancelled() {
                        break;
                    }
                    match is_present(file) {
                        Ok(true) => {}
                        Ok(false) => missing.lock().unwrap().push((i, file.clone())),
                        Err(e) => {
                            failure.lock().unwrap().get_or_insert(e);
                            next.store(usize::MAX / 2, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().unwrap() {
        return Err(e);
    }
    if monitor.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let mut missing = missing.into_inner().unwrap();
    // In the order planned (the game first), whichever thread found them.
    missing.sort_by_key(|(i, _)| *i);
    let missing: Vec<Wanted> = missing.into_iter().map(|(_, f)| f).collect();
    Ok((files.len() - missing.len(), missing))
}

/// Has every one of `files`, a few at once, counting their bytes as `stage`. The first
/// failure stops the rest; every whole file is kept.
pub(crate) fn fetch_all(
    agent: &ureq::Agent,
    source: &Source,
    files: &[Wanted],
    stage: Stage,
    monitor: &Monitor,
) -> Result<DownloadStats, DownloadError> {
    let total: u64 = files.iter().map(|f| f.size).sum();
    monitor.begin(stage, total as usize);
    let next = AtomicUsize::new(0);
    let stats = Mutex::new(DownloadStats::default());
    let failure: Mutex<Option<DownloadError>> = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..WORKERS {
            s.spawn(|| {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    match fetch(agent, source, file, monitor) {
                        Ok(downloaded) => {
                            let mut stats = stats.lock().unwrap();
                            if downloaded {
                                stats.downloaded += 1;
                                stats.bytes += file.size;
                            } else {
                                stats.present += 1;
                            }
                        }
                        Err(e) => {
                            // The first reason is the one told; the others stop.
                            failure.lock().unwrap().get_or_insert(e);
                            next.store(usize::MAX / 2, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().unwrap() {
        return Err(e);
    }
    if monitor.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    Ok(stats.into_inner().unwrap())
}

#[cfg(test)]
mod tests;
