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
                               --build <platform>=<file>=<url> [--build ...]";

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
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(USAGE.into());
        };
        match flag.as_str() {
            "--version" => version = Some(value.clone()),
            "--out" => out = Some(PathBuf::from(value)),
            "--days" => days = value.parse().map_err(|_| USAGE)?,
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
    let (Some(version), Some(out)) = (version, out) else {
        return Err(USAGE.into());
    };
    if builds.is_empty() {
        return Err(USAGE.into());
    }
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
}
