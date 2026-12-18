use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::*;

const NOW: u64 = 1_800_000_000;
const PLATFORM: &str = "linux-x86_64";
static GO: AtomicBool = AtomicBool::new(false);

/// A file and how often it was asked for.
type Served = (Vec<u8>, usize);

/// Files by path, as a web server has them.
#[derive(Clone, Default)]
struct Files(Arc<Mutex<HashMap<String, Served>>>);

impl Files {
    fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.0
            .lock()
            .unwrap()
            .insert(path.into(), (bytes.into(), 0));
    }

    fn asked(&self, path: &str) -> usize {
        self.0.lock().unwrap().get(path).map_or(0, |f| f.1)
    }

    fn serve(&self) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", server.local_addr().unwrap());
        let files = self.clone();
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = first.split(' ').nth(1).unwrap();
                let file = files.0.lock().unwrap().get_mut(path).map(|f| {
                    f.1 += 1;
                    f.0.clone()
                });
                let (status, body) = match file {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        at
    }
}

struct Setup {
    files: Files,
    at: String,
    key: Vec<u8>,
    source: Source,
    dir: tempfile::TempDir,
}

const BUILD: &[u8] = b"the new program";

impl Setup {
    fn new() -> Setup {
        let files = Files::default();
        let at = files.serve();
        let (key, public) = new_key().unwrap();
        files.put("/build", BUILD);
        Setup {
            source: Source {
                url: format!("{at}/list"),
                keys: vec![public],
                retry_wait: Duration::from_millis(1),
            },
            files,
            at,
            key,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn list(&self, serial: u64, version: &str) -> List {
        List {
            serial,
            expires: NOW + 100,
            version: version.into(),
            builds: vec![Build {
                platform: PLATFORM.into(),
                url: format!("{}/build", self.at),
                size: BUILD.len() as u64,
                sha256: hex(&Sha256::digest(BUILD)),
            }],
        }
    }

    fn publish(&self, list: &List) {
        self.files.put("/list", list.sign(&self.key).unwrap());
    }

    fn check(&self) -> Result<Option<Update>, Error> {
        check(&self.source, self.dir.path(), "1.0.0", PLATFORM, NOW, &GO)
    }

    fn stage(&self, update: &Update) -> Result<Staged, Error> {
        let got = AtomicU64::new(0);
        stage(&self.source, update, self.dir.path(), &got, &GO)
    }

    fn staged(&self, own: &str) -> Option<Staged> {
        let dir = self.dir.path();
        staged(&self.source.keys, dir, dir, own, PLATFORM)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn a_newer_version_is_found_staged_and_found_again() {
    let s = Setup::new();
    s.publish(&s.list(5, "1.1.0"));
    let update = s.check().unwrap().unwrap();
    assert_eq!(update.version, "1.1.0");
    let staged = s.stage(&update).unwrap();
    assert_eq!(std::fs::read(&staged.file).unwrap(), BUILD);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&staged.file)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    assert_eq!(s.staged("1.0.0"), Some(staged.clone()));
    // Asked for again, it isn't downloaded again.
    assert_eq!(s.stage(&update).unwrap(), staged);
    assert_eq!(s.files.asked("/build"), 1);
    // Once that version runs, what was staged goes.
    assert_eq!(s.staged("1.1.0"), None);
    assert_eq!(s.names(), ["update-seen"]);
}

#[test]
fn the_same_an_older_and_another_platforms_version_are_no_updates() {
    let s = Setup::new();
    for (serial, version) in [(1, "1.0.0"), (2, "0.9.9"), (3, "1.0")] {
        s.publish(&s.list(serial, version));
        assert_eq!(s.check().unwrap(), None, "{version}");
    }
    let mut list = s.list(4, "2.0.0");
    list.builds[0].platform = "windows-x86_64".into();
    s.publish(&list);
    assert_eq!(s.check().unwrap(), None);
}

#[test]
fn only_our_signature_counts() {
    let s = Setup::new();
    let good = s.list(1, "1.1.0").sign(&s.key).unwrap();
    let refused = |text: &str| {
        s.files.put("/list", text);
        assert!(matches!(s.check(), Err(Error::Signature)), "{text}");
    };
    // Another's key.
    refused(&s.list(1, "1.1.0").sign(&new_key().unwrap().0).unwrap());
    // Changed after signing, in the list or the signature.
    refused(&good.replace("1.1.0", "1.1.1"));
    refused(&format!("{good} "));
    let flipped = if good.starts_with('0') { "1" } else { "0" };
    refused(&format!("{flipped}{}", &good[1..]));
    refused(good.split_once('\n').unwrap().1);
    refused("");
    refused("\n{}");
    // The same JSON signed without the context.
    let body = good.split_once('\n').unwrap().1;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8_maybe_unchecked(&s.key).unwrap();
    refused(&format!(
        "{}\n{body}",
        hex(pair.sign(body.as_bytes()).as_ref())
    ));
    // No keys, no updates.
    assert!(matches!(
        List::verified(good.as_bytes(), &[]),
        Err(Error::Signature)
    ));
    // Either of two keys will do, so one can follow another.
    let keys = [new_key().unwrap().1, s.source.keys[0]];
    assert!(List::verified(good.as_bytes(), &keys).is_ok());
    // Nothing refused was noted as seen.
    assert!(s.names().is_empty());
}

#[test]
fn an_expired_list_is_refused() {
    let s = Setup::new();
    let mut list = s.list(9, "1.1.0");
    list.expires = NOW;
    s.publish(&list);
    assert!(matches!(s.check(), Err(Error::Expired)));
    assert!(s.names().is_empty());
    list.expires = NOW + 1;
    s.publish(&list);
    assert!(s.check().unwrap().is_some());
}

#[test]
fn an_older_list_is_refused_once_a_newer_was_seen() {
    let s = Setup::new();
    s.publish(&s.list(7, "1.2.0"));
    s.check().unwrap();
    s.publish(&s.list(6, "1.1.0"));
    assert!(matches!(
        s.check(),
        Err(Error::Rollback { serial: 6, seen: 7 })
    ));
    // The same one again is fine.
    s.publish(&s.list(7, "1.2.0"));
    assert!(s.check().unwrap().is_some());
    // A version withdrawn by a newer list is not installed from before.
    let update = s.check().unwrap().unwrap();
    s.stage(&update).unwrap();
    s.publish(&s.list(8, "1.0.0"));
    assert_eq!(s.check().unwrap(), None);
    assert_eq!(s.staged("1.0.0"), None);
    assert_eq!(s.names(), ["update-seen"]);
}

#[test]
fn a_wrong_download_is_not_kept() {
    let s = Setup::new();
    s.publish(&s.list(1, "1.1.0"));
    let update = s.check().unwrap().unwrap();
    let longer = [BUILD, b"!"].concat();
    for wrong in [&b"the bad program"[..], b"the new", &longer] {
        s.files.put("/build", wrong);
        assert!(matches!(s.stage(&update), Err(Error::Mismatch(_))));
        assert_eq!(s.files.asked("/build"), TRIES as usize);
        assert_eq!(s.names(), ["update-seen"]);
    }
}

#[test]
fn a_build_changed_after_staging_is_not_installed() {
    let s = Setup::new();
    s.publish(&s.list(1, "1.1.0"));
    let staged = s.stage(&s.check().unwrap().unwrap()).unwrap();
    std::fs::write(&staged.file, b"the bad program").unwrap();
    assert_eq!(s.staged("1.0.0"), None);
    assert_eq!(s.names(), ["update-seen"]);
}

#[test]
fn stopping_and_a_missing_server_say_so() {
    let s = Setup::new();
    assert!(matches!(s.check(), Err(Error::Network(_))));
    s.publish(&s.list(1, "1.1.0"));
    let update = s.check().unwrap().unwrap();
    let stop = AtomicBool::new(true);
    let got = AtomicU64::new(0);
    let r = stage(&s.source, &update, s.dir.path(), &got, &stop);
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(s.names(), ["update-seen"]);
}

#[test]
fn versions_are_numbers_and_compare_so() {
    assert!(newer("1.10.0", "1.9.3"));
    assert!(newer("1.0.1", "1.0"));
    assert!(!newer("1.0", "1.0.0"));
    for odd in ["1.0.0-beta", "", "1..2", "+1.0", "v2.0"] {
        assert!(!newer(odd, "0.1") && !newer("9", odd), "{odd}");
        assert!(
            Setup::new()
                .list(1, odd)
                .sign(&new_key().unwrap().0)
                .is_err()
        );
    }
}
