//! Where the exporter bundle comes from: the executable itself in a release build, a file in
//! any other.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::hash::{sha256_file, sha256_hex};

pub const BUNDLE_NAME: &str = "ruthenium-exporters.jar";

/// The bundle this build carries (the `bundled-exporters` feature).
#[cfg(feature = "bundled-exporters")]
const BUILT_IN: Option<&[u8]> = Some(include_bytes!(concat!(
    env!("OUT_DIR"),
    "/ruthenium-exporters.jar"
)));
#[cfg(not(feature = "bundled-exporters"))]
const BUILT_IN: Option<&[u8]> = None;

/// An exporter bundle to run.
#[derive(Clone, PartialEq, Eq)]
pub enum Bundle {
    File(PathBuf),
    /// The jar's bytes, in the executable.
    BuiltIn(&'static [u8]),
}

impl Bundle {
    /// The bundle to use: `explicit`, then `RUTHENIUM_EXPORTERS`, then the one this build
    /// carries. A build without one looks next to the executable, then in `../java/` from
    /// it (`target/java/` in a development build).
    pub fn find(explicit: Option<&Path>) -> Option<Bundle> {
        let named = explicit.map(Path::to_owned).or_else(|| {
            std::env::var_os("RUTHENIUM_EXPORTERS")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        });
        choose(named, BUILT_IN, std::env::current_exe().ok().as_deref())
    }

    /// Lowercase hex SHA-256 of the jar.
    pub(super) fn sha256(&self) -> io::Result<String> {
        match self {
            Bundle::File(path) => sha256_file(path),
            Bundle::BuiltIn(bytes) => Ok(sha256_hex(bytes)),
        }
    }

    /// Runs `f` with the jar as a file. A built-in one is written to `dir` for as long as
    /// `f` runs, anew each time: what a file of its name held before is never used.
    pub(super) fn with_file<T, E: From<io::Error>>(
        &self,
        dir: &Path,
        f: impl FnOnce(&Path) -> Result<T, E>,
    ) -> Result<T, E> {
        match self {
            Bundle::File(path) => f(&std::path::absolute(path)?),
            Bundle::BuiltIn(bytes) => {
                std::fs::create_dir_all(dir)?;
                let path = std::path::absolute(dir.join(BUNDLE_NAME))?;
                std::fs::write(&path, bytes)?;
                let result = f(&path);
                // Left behind, it is only a file written over next time.
                let _ = std::fs::remove_file(&path);
                result
            }
        }
    }
}

impl fmt::Display for Bundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Bundle::File(path) => write!(f, "{}", path.display()),
            Bundle::BuiltIn(_) => f.write_str("built in"),
        }
    }
}

impl fmt::Debug for Bundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bundle({self})")
    }
}

/// [`Bundle::find`] without its surroundings. A build that carries a bundle never looks
/// beside the executable: that is often the downloads folder, where another download could
/// have put a jar of this name, and what the bundle holds is run.
fn choose(
    named: Option<PathBuf>,
    built_in: Option<&'static [u8]>,
    exe: Option<&Path>,
) -> Option<Bundle> {
    if let Some(path) = named {
        return Some(Bundle::File(path));
    }
    if let Some(bytes) = built_in {
        return Some(Bundle::BuiltIn(bytes));
    }
    let dir = exe?.parent()?;
    [
        Some(dir.join(BUNDLE_NAME)),
        dir.parent().map(|up| up.join("java").join(BUNDLE_NAME)),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
    .map(Bundle::File)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAR: &[u8] = b"PK\x03\x04 a jar";

    #[test]
    fn a_carried_bundle_wins_over_files_beside_the_executable() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("bin/ruthenium");
        let beside = t.path().join("bin").join(BUNDLE_NAME);
        let dev = t.path().join("java").join(BUNDLE_NAME);
        for p in [&beside, &dev] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"planted").unwrap();
        }
        let exe = Some(exe.as_path());
        assert_eq!(choose(None, Some(JAR), exe), Some(Bundle::BuiltIn(JAR)));
        // One named by the player is used all the same.
        let named = PathBuf::from("mine.jar");
        assert_eq!(
            choose(Some(named.clone()), Some(JAR), exe),
            Some(Bundle::File(named))
        );
        // A build without one takes the file beside it, then the development one.
        assert_eq!(choose(None, None, exe), Some(Bundle::File(beside.clone())));
        std::fs::remove_file(&beside).unwrap();
        assert_eq!(choose(None, None, exe), Some(Bundle::File(dev.clone())));
        std::fs::remove_file(&dev).unwrap();
        assert_eq!(choose(None, None, exe), None);
    }

    #[test]
    fn a_carried_bundle_is_a_file_only_while_it_runs() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("work");
        let path = dir.join(BUNDLE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"something longer that was here before").unwrap();
        let read = Bundle::BuiltIn(JAR)
            .with_file(&dir, |p| {
                assert!(p.is_absolute());
                std::fs::read(p)
            })
            .unwrap();
        assert_eq!(read, JAR);
        assert!(!path.exists());
        // Gone after a failure too.
        let failed: io::Result<()> =
            Bundle::BuiltIn(JAR).with_file(&dir, |_| Err(io::Error::other("no")));
        assert!(failed.is_err() && !path.exists());
        // A file of the player's stays where it is.
        std::fs::write(&path, JAR).unwrap();
        let file = Bundle::File(path.clone());
        file.with_file(&dir, |p| std::fs::read(p)).unwrap();
        assert!(path.exists());
        // The same jar is the same input to the step, wherever it came from.
        assert_eq!(
            file.sha256().unwrap(),
            Bundle::BuiltIn(JAR).sha256().unwrap()
        );
    }

    #[cfg(feature = "bundled-exporters")]
    #[test]
    fn this_build_carries_the_exporters() {
        let Some(Bundle::BuiltIn(jar)) = choose(None, BUILT_IN, None) else {
            panic!("no built-in bundle");
        };
        let main = b"dev/ruthenium/exporters/Main.class";
        assert!(jar.windows(main.len()).any(|w| w == main));
    }
}
