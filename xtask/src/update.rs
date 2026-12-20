//! `cargo xtask update-key` and `update-list`: signing what the updater reads
//! (crates/ruthenium-update).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use ruthenium_update::{Build, KEYS, List, hex, new_key, public_key, unhex};
use sha2::{Digest, Sha256};

/// The signing key, in hex (a CI secret).
const KEY_VAR: &str = "RUTHENIUM_UPDATE_KEY";
const USAGE: &str = "usage: cargo xtask update-key <file>
       cargo xtask update-list --version <1.2.3> --out <file> [--days <n>]
                               --build <platform>=<file>=<url> [--build ...]
       cargo xtask update-list --renew <list> --out <file> [--days <n>]";

fn done(result: Result<String, String>) -> ExitCode {
    match result {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

pub fn key(args: &[String]) -> ExitCode {
    let [file] = args else {
        return done(Err(USAGE.into()));
    };
    done(write_key(Path::new(file)))
}

fn write_key(file: &Path) -> Result<String, String> {
    use std::io::Write;
    let (key, public) = new_key()?;
    let mut options = std::fs::OpenOptions::new();
    // Never over a key that is there.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(file)
        .and_then(|mut f| writeln!(f, "{}", hex(&key)))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let bytes: Vec<String> = public.iter().map(|b| format!("0x{b:02x}")).collect();
    Ok(format!(
        "The signing key is in {}: the CI secret {KEY_VAR}. Keep a copy offline, and never commit it.\n\
         Its public half, for KEYS in crates/ruthenium-update/src/lib.rs:\n[{}]",
        file.display(),
        bytes.join(", ")
    ))
}

pub fn list(args: &[String]) -> ExitCode {
    let key = std::env::var(KEY_VAR).map_err(|_| format!("{KEY_VAR} is not set"));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    done(key.and_then(|k| write_list(args, &k, KEYS, now)))
}

fn write_list(args: &[String], key: &str, keys: &[[u8; 32]], now: u64) -> Result<String, String> {
    let key = unhex(key.trim().as_bytes()).ok_or(format!("{KEY_VAR} is not hex"))?;
    // Installed copies would refuse it, so better now than then.
    if !keys.contains(&public_key(&key)?) {
        return Err("KEYS in crates/ruthenium-update doesn't have this key's public half".into());
    }
    let (mut version, mut out, mut days, mut builds) = (None, None, 90u64, Vec::new());
    let mut renew = None;
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(USAGE.into());
        };
        match flag.as_str() {
            "--version" => version = Some(value.clone()),
            "--out" => out = Some(PathBuf::from(value)),
            "--days" => days = value.parse().map_err(|_| USAGE)?,
            "--renew" => renew = Some(PathBuf::from(value)),
            "--build" => {
                let mut parts = value.splitn(3, '=');
                let (Some(platform), Some(file), Some(url)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(USAGE.into());
                };
                let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
                builds.push(Build {
                    platform: platform.into(),
                    url: url.into(),
                    size: bytes.len() as u64,
                    sha256: hex(&Sha256::digest(&bytes)),
                });
            }
            _ => return Err(USAGE.into()),
        }
    }
    let Some(out) = out else {
        return Err(USAGE.into());
    };
    let (version, builds) = match (renew, version) {
        (Some(old), None) if builds.is_empty() => renewed(&old, keys, now)?,
        (None, Some(version)) if !builds.is_empty() => (version, builds),
        _ => return Err(USAGE.into()),
    };
    let list = List {
        // The time: it goes up by itself, with nothing to keep between releases.
        serial: now,
        expires: now + days * 24 * 60 * 60,
        version,
        builds,
    };
    std::fs::write(&out, list.sign(&key)?).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!(
        "{}: {} for {} platform(s), good for {days} days",
        out.display(),
        list.version,
        list.builds.len()
    ))
}

/// What a list that is out there says, to be said again for longer: the same version and
/// the same builds, as one of our keys signed them. Nothing is downloaded or hashed
/// again, so a file changed on the server since is not signed by this. A list past its
/// time is taken too: that is the one most in need of this.
fn renewed(old: &Path, keys: &[[u8; 32]], now: u64) -> Result<(String, Vec<Build>), String> {
    let text = std::fs::read(old).map_err(|e| format!("{}: {e}", old.display()))?;
    let list = List::verified(&text, keys).map_err(|e| format!("{}: {e}", old.display()))?;
    // The serial is the time: a list from the future would make the new one an old one.
    if list.serial >= now {
        return Err(format!(
            "{}: its serial {} is not before now ({now})",
            old.display(),
            list.serial
        ));
    }
    Ok((list.version, list.builds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_list_is_one_the_updater_takes() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        write_key(Path::new(&at("key"))).unwrap();
        assert!(write_key(Path::new(&at("key"))).is_err(), "kept");
        let key = std::fs::read_to_string(at("key")).unwrap();
        let public = public_key(&unhex(key.trim().as_bytes()).unwrap()).unwrap();
        std::fs::write(at("program"), "program").unwrap();
        let args: Vec<String> = [
            "--version",
            "1.2.3",
            "--out",
            &at("list"),
            "--build",
            &format!("linux-x86_64={}=https://example.com/a?b=c", at("program")),
        ]
        .map(String::from)
        .to_vec();
        write_list(&args, &key, &[public], 1000).unwrap();
        let list = List::verified(&std::fs::read(at("list")).unwrap(), &[public]).unwrap();
        assert_eq!((list.serial, list.expires), (1000, 1000 + 90 * 86400));
        let build = list.build("linux-x86_64").unwrap();
        assert_eq!(
            (build.size, build.url.as_str()),
            (7, "https://example.com/a?b=c")
        );
        // Builds come over https only.
        let mut plain = args.clone();
        plain[5] = plain[5].replace("https:", "http:");
        assert!(write_list(&plain, &key, &[public], 1000).is_err());
        // A key the program doesn't know signs nothing.
        assert!(write_list(&args, &key, &[new_key().unwrap().1], 1000).is_err());
    }

    #[test]
    fn a_renewed_list_says_the_same_for_longer() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        let (key, public) = new_key().unwrap();
        let key = hex(&key);
        std::fs::write(at("program"), "program").unwrap();
        let build = format!("linux-x86_64={}=https://example.com/a", at("program"));
        let first = [
            "--version",
            "1.2.3",
            "--out",
            &at("list"),
            "--build",
            &build,
        ]
        .map(String::from)
        .to_vec();
        write_list(&first, &key, &[public], 1000).unwrap();
        let old = List::verified(&std::fs::read(at("list")).unwrap(), &[public]).unwrap();

        // The file the list names is gone or changed: a renewal never reads it.
        std::fs::write(at("program"), "something else").unwrap();
        let again = ["--renew", &at("list"), "--out", &at("new"), "--days", "30"]
            .map(String::from)
            .to_vec();
        // Past the old list's time, 90 days after 1000.
        let later = 1000 + 100 * 86400;
        write_list(&again, &key, &[public], later).unwrap();
        let new = List::verified(&std::fs::read(at("new")).unwrap(), &[public]).unwrap();
        assert_eq!((new.serial, new.expires), (later, later + 30 * 86400));
        assert_eq!((&new.version, &new.builds), (&old.version, &old.builds));

        // Another key in KEYS may renew it: the spare, once the first is gone.
        let (spare, spare_public) = new_key().unwrap();
        write_list(&again, &hex(&spare), &[public, spare_public], later).unwrap();
        let by_spare = std::fs::read(at("new")).unwrap();
        assert!(List::verified(&by_spare, &[spare_public]).is_ok());
        assert!(List::verified(&by_spare, &[public]).is_err());

        // Not a list one of our keys signed: nothing to say again.
        assert!(write_list(&again, &key, &[spare_public], later).is_err());
        let mut changed = std::fs::read_to_string(at("list")).unwrap();
        changed = changed.replace("1.2.3", "9.9.9");
        std::fs::write(at("changed"), changed).unwrap();
        let of_changed = ["--renew", &at("changed"), "--out", &at("new")]
            .map(String::from)
            .to_vec();
        assert!(write_list(&of_changed, &key, &[public], later).is_err());
        // Nor one from a time still to come, which the new one would be older than.
        assert!(write_list(&again, &key, &[public], 1000).is_err());
        assert!(write_list(&again, &key, &[public], 999).is_err());
        // It is one or the other: a renewal takes no version or builds of its own.
        let mut both = again.clone();
        both.extend(["--version".to_owned(), "1.2.4".to_owned()]);
        assert!(write_list(&both, &key, &[public], later).is_err());
        let mut both = again.clone();
        both.extend(["--build".to_owned(), build.clone()]);
        assert!(write_list(&both, &key, &[public], later).is_err());
    }
}
