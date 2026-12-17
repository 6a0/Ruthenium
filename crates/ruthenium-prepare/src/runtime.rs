//! Mojang's Java runtime, downloaded for the Java steps when no Java that can run them is
//! installed.
//!
//! It is the runtime the official launcher gets for the version (its component, e.g.
//! `java-runtime-epsilon`), from the same list. Runtimes are updated, so they are not
//! pinned: the list names the manifest by SHA-1, and the manifest names every file by
//! SHA-1 and size, each checked as it comes ([`crate::download`]). Only for a player
//! allowed to download ([`crate::job::Request::download`]). Layout:
//!
//! ```text
//! <cache>/runtime/<component>/...                  as the manifest has it
//! <cache>/runtime/<component>/.ruthenium-runtime   the manifest's SHA-1, once complete
//! ```

use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::download::{
    self, DownloadError, Source, Wanted, fetch_all, get_bytes, hex, io_err, json,
};
use crate::job::{Monitor, Stage};
use crate::version::JavaRequirement;

const MARKER: &str = ".ruthenium-runtime";

/// Mojang's name for this computer in the runtime list; none where Mojang has no runtime
/// (Linux on ARM, 32-bit systems).
pub fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux"),
        ("macos", "aarch64") => Some("mac-os-arm64"),
        ("macos", "x86_64") => Some("mac-os"),
        ("windows", "x86_64") => Some("windows-x64"),
        ("windows", "aarch64") => Some("windows-arm64"),
        _ => None,
    }
}

/// Where a downloaded runtime goes.
pub fn dir(cache: &Path, req: &JavaRequirement) -> PathBuf {
    cache.join("runtime").join(req.component)
}

/// The downloaded runtime's folder, if a download of it finished.
pub fn installed(cache: &Path, req: &JavaRequirement) -> Option<PathBuf> {
    let dir = dir(cache, req);
    dir.join(MARKER).is_file().then_some(dir)
}

/// A manifest's path as one under the runtime's folder: plain names only, so nothing
/// lands outside it.
fn safe_rel(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.split('/') {
        if matches!(part, "" | "." | "..") || part.contains(['\\', ':']) {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

/// Whether a link at `link` to `target` (relative to the link's folder) points inside
/// the runtime's folder.
fn link_stays_inside(link: &str, target: &str) -> bool {
    if target.starts_with('/') || target.contains(['\\', ':']) {
        return false;
    }
    let mut at: Vec<&str> = link.split('/').collect();
    at.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if at.pop().is_none() {
                    return false;
                }
            }
            name => at.push(name),
        }
    }
    !at.is_empty()
}

#[cfg(unix)]
fn make_link(at: &Path, target: &str) -> Result<(), DownloadError> {
    if std::fs::read_link(at).is_ok_and(|t| t == Path::new(target)) {
        return Ok(());
    }
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    match std::fs::remove_file(at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err(at)(e)),
        _ => {}
    }
    std::os::unix::fs::symlink(target, at).map_err(io_err(at))
}

/// (Mojang's Windows runtimes have no links.)
#[cfg(not(unix))]
fn make_link(at: &Path, _target: &str) -> Result<(), DownloadError> {
    Err(DownloadError::Metadata(format!(
        "{}: a link, which this system's runtime should not have",
        at.display()
    )))
}

/// Downloads Mojang's runtime for `req` into `cache` ([`dir`]) and says where it is.
/// Safe to re-run: files already there with the right hash are kept.
pub fn download(
    req: &JavaRequirement,
    cache: &Path,
    source: &Source,
    monitor: &Monitor,
) -> Result<PathBuf, DownloadError> {
    let bad = DownloadError::Metadata;
    let platform =
        platform().ok_or_else(|| bad("Mojang has no Java runtime for this computer".into()))?;
    monitor.begin(Stage::Runtime, 0);
    let agent = download::agent();
    let list = json(
        &get_bytes(&agent, source, &source.runtimes, monitor)?,
        "the runtime list",
    )?;
    let manifest = &list[platform][req.component][0]["manifest"];
    let (Some(url), Some(sha1)) = (manifest["url"].as_str(), manifest["sha1"].as_str()) else {
        return Err(bad(format!("no {} for {platform}", req.component)));
    };
    let bytes = get_bytes(&agent, source, url, monitor)?;
    if hex(&Sha1::digest(&bytes)) != sha1 {
        return Err(bad("the runtime's manifest doesn't match the list".into()));
    }
    let manifest = json(&bytes, "the runtime's manifest")?;
    let entries = manifest["files"]
        .as_object()
        .ok_or_else(|| bad("the runtime's manifest has no files".into()))?;

    let root = dir(cache, req);
    let marker = root.join(MARKER);
    let _ = std::fs::remove_file(&marker);
    let mut files = Vec::new();
    let mut links = Vec::new();
    for (path, entry) in entries {
        let rel = safe_rel(path)
            .ok_or_else(|| bad(format!("{path:?} would be outside the runtime's folder")))?;
        match entry["type"].as_str() {
            Some("directory") => {
                let d = root.join(&rel);
                std::fs::create_dir_all(&d).map_err(io_err(&d))?;
            }
            Some("file") => {
                let raw = &entry["downloads"]["raw"];
                let (Some(url), Some(sha1), Some(size)) = (
                    raw["url"].as_str(),
                    raw["sha1"].as_str(),
                    raw["size"].as_u64(),
                ) else {
                    return Err(bad(format!("{path}: no download")));
                };
                files.push(Wanted {
                    url: url.to_owned(),
                    dst: root.join(&rel),
                    sha1: sha1.to_owned(),
                    size,
                    executable: entry["executable"].as_bool().unwrap_or(false),
                });
            }
            Some("link") => {
                let target = entry["target"]
                    .as_str()
                    .filter(|t| link_stays_inside(path, t))
                    .ok_or_else(|| bad(format!("{path}: a link outside the runtime's folder")))?;
                links.push((root.join(&rel), target.to_owned()));
            }
            other => return Err(bad(format!("{path}: an entry of kind {other:?}"))),
        }
    }
    fetch_all(&agent, source, &files, Stage::Runtime, monitor)?;
    for (at, target) in &links {
        make_link(at, target)?;
    }
    std::fs::write(&marker, sha1).map_err(io_err(&marker))?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_links_stay_inside_the_runtime() {
        assert_eq!(
            safe_rel("bin/java"),
            Some(PathBuf::from("bin").join("java"))
        );
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "bin/../../x",
            "a//b",
            "C:/x",
            "a\\..\\b",
            "./x",
        ] {
            assert_eq!(safe_rel(bad), None, "{bad}");
        }
        assert!(link_stays_inside(
            "legal/java.compiler/LICENSE",
            "../java.base/LICENSE"
        ));
        assert!(link_stays_inside("lib/a", "b"));
        assert!(!link_stays_inside("lib/a", "../../b"));
        assert!(!link_stays_inside("a", "../b"));
        assert!(!link_stays_inside("lib/a", "/usr/lib/b"));
        // Back up to the folder itself is not a file in it.
        assert!(!link_stays_inside("lib/a", ".."));
    }
}
