//! The download against a small local server standing in for Mojang's.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::*;
use crate::version::{AssetIndex, JavaRequirement, Library, Pinned};

/// What the server has: a path's bytes, and how many requests for it fail first (500), or
/// whether it always sends something else.
#[derive(Default)]
struct Files {
    bytes: HashMap<String, Vec<u8>>,
    fail_first: HashMap<String, u32>,
    corrupt: Vec<String>,
    asked: Vec<String>,
}

struct Server {
    base: String,
    files: Arc<Mutex<Files>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let files = Arc::new(Mutex::new(Files::default()));
        let shared = files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let files = shared.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split(' ').nth(1).unwrap_or("").to_owned();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                            break;
                        }
                    }
                    let (status, body) = {
                        let mut f = files.lock().unwrap();
                        f.asked.push(path.clone());
                        let fails = f.fail_first.get(&path).copied().unwrap_or(0);
                        if fails > 0 {
                            f.fail_first.insert(path.clone(), fails - 1);
                            ("500 Internal Server Error", Vec::new())
                        } else if f.corrupt.contains(&path) {
                            let mut b = f.bytes[&path].clone();
                            b[0] ^= 1;
                            ("200 OK", b)
                        } else {
                            match f.bytes.get(&path) {
                                Some(b) => ("200 OK", b.clone()),
                                None => ("404 Not Found", Vec::new()),
                            }
                        }
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        Server { base, files }
    }

    fn put(&self, path: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().bytes.insert(path.into(), bytes);
    }

    fn source(&self) -> Source {
        Source {
            manifest: format!("{}/manifest.json", self.base),
            libraries: format!("{}/maven", self.base),
            resources: format!("{}/resources", self.base),
            runtimes: format!("{}/runtimes.json", self.base),
            retry_wait: Duration::from_millis(1),
        }
    }

    fn asked(&self, path: &str) -> usize {
        let f = self.files.lock().unwrap();
        f.asked.iter().filter(|p| *p == path).count()
    }
}

fn sha1_hex(bytes: &[u8]) -> String {
    hex(&Sha1::digest(bytes))
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

const CLIENT: &[u8] = b"the client jar";
const LIB: &[u8] = b"a library";
const OLDER: &[u8] = b"an older library";
const SOUND: &[u8] = b"a sound";
const LANG: &[u8] = b"{\"a\": \"b\"}";

/// A version made up for the test, served by `server` the way Mojang serves one.
fn serve_version(server: &Server) -> &'static GameVersion {
    let index = format!(
        r#"{{"objects": {{
            "minecraft/sounds/a.ogg": {{"hash": "{}", "size": {}}},
            "minecraft/sounds/same.ogg": {{"hash": "{}", "size": {}}},
            "minecraft/lang/de_de.json": {{"hash": "{}", "size": {}}}
        }}}}"#,
        sha1_hex(SOUND),
        SOUND.len(),
        sha1_hex(SOUND),
        SOUND.len(),
        sha1_hex(LANG),
        LANG.len()
    );
    let entries = asset_index::parse(index.as_bytes()).unwrap();
    let version = Box::leak(Box::new(GameVersion {
        id: "9.9",
        client_jar: Pinned {
            sha1: leak(sha1_hex(CLIENT)),
            size: CLIENT.len() as u64,
        },
        asset_index: AssetIndex {
            id: "99",
            pinned_sha256: leak(asset_index::pinned_digest(&entries)),
        },
        java: JavaRequirement {
            component: "java-runtime-test",
            major: 25,
        },
        libraries: Box::leak(Box::new([
            Library {
                name: "org.example:lib:1.0",
                path: "org/example/lib/1.0/lib-1.0.jar",
                sha1: leak(sha1_hex(LIB)),
                size: LIB.len() as u64,
            },
            // Not in the details any more (they name a newer one): fetched by its path.
            Library {
                name: "org.example:older:1.0",
                path: "org/example/older/1.0/older-1.0.jar",
                sha1: leak(sha1_hex(OLDER)),
                size: OLDER.len() as u64,
            },
        ])),
    }));
    let b = &server.base;
    let details = format!(
        r#"{{"id": "9.9",
            "assetIndex": {{"id": "99", "sha1": "{}", "url": "{b}/index.json"}},
            "downloads": {{"client": {{"sha1": "{}", "size": {}, "url": "{b}/client.jar"}}}},
            "libraries": [{{"name": "org.example:lib:1.0", "downloads": {{"artifact": {{
                "path": "org/example/lib/1.0/lib-1.0.jar", "sha1": "{}", "size": {},
                "url": "{b}/libraries/lib-1.0.jar"}}}}}},
                {{"name": "org.example:older:1.1", "downloads": {{"artifact": {{
                "path": "org/example/older/1.1/older-1.1.jar", "sha1": "{}", "size": 3,
                "url": "{b}/libraries/older-1.1.jar"}}}}}}]}}"#,
        sha1_hex(index.as_bytes()),
        version.client_jar.sha1,
        CLIENT.len(),
        sha1_hex(LIB),
        LIB.len(),
        sha1_hex(b"new")
    );
    let manifest = format!(
        r#"{{"versions": [{{"id": "9.8", "url": "{b}/nothing.json", "sha1": "00"}},
            {{"id": "9.9", "url": "{b}/9.9.json", "sha1": "{}"}}]}}"#,
        sha1_hex(details.as_bytes())
    );
    server.put("/manifest.json", manifest.into_bytes());
    server.put("/9.9.json", details.into_bytes());
    server.put("/index.json", index.into_bytes());
    server.put("/client.jar", CLIENT.to_vec());
    server.put("/libraries/lib-1.0.jar", LIB.to_vec());
    server.put("/maven/org/example/older/1.0/older-1.0.jar", OLDER.to_vec());
    for b in [SOUND, LANG] {
        let h = sha1_hex(b);
        server.put(&format!("/resources/{}/{h}", &h[..2]), b.to_vec());
    }
    version
}

fn object(cache: &Path, bytes: &[u8]) -> PathBuf {
    let h = sha1_hex(bytes);
    cache.join("assets/objects").join(&h[..2]).join(h)
}

#[test]
fn the_files_land_where_an_import_puts_them_and_a_second_run_downloads_nothing() {
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    let monitor = Monitor::default();
    let (imported, stats) = download(version, &cache, &server.source(), &monitor).unwrap();
    // The jar, the libraries, and two objects (one file is named twice in the index).
    assert_eq!((stats.downloaded, stats.present), (5, 0));
    let total = (CLIENT.len() + LIB.len() + OLDER.len() + SOUND.len() + LANG.len()) as u64;
    assert_eq!(stats.bytes, total);
    let p = monitor.progress();
    assert_eq!(
        (p.stage, p.done, p.total),
        (Stage::Downloading, total as usize, total as usize)
    );
    assert_eq!(std::fs::read(&imported.client_jar).unwrap(), CLIENT);
    assert_eq!(
        std::fs::read(imported.libraries.join("org/example/lib/1.0/lib-1.0.jar")).unwrap(),
        LIB
    );
    assert_eq!(
        std::fs::read(
            imported
                .libraries
                .join("org/example/older/1.0/older-1.0.jar")
        )
        .unwrap(),
        OLDER
    );
    assert_eq!(server.asked("/libraries/older-1.1.jar"), 0);
    assert_eq!(std::fs::read(object(&cache, SOUND)).unwrap(), SOUND);
    assert!(imported.asset_index().is_file());
    assert!(
        import::open(version, &cache).is_some(),
        "the import marker is written"
    );

    let (_, again) = download(version, &cache, &server.source(), &Monitor::default()).unwrap();
    assert_eq!((again.downloaded, again.present), (0, 5));
    assert_eq!(server.asked("/client.jar"), 1);
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn only_what_is_missing_is_downloaded_and_counted() {
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    let imported = Imported::at(version, &cache);
    put(&imported.client_jar, CLIENT);
    put(
        &imported.libraries.join("org/example/lib/1.0/lib-1.0.jar"),
        LIB,
    );
    put(&object(&cache, SOUND), SOUND);
    let monitor = Monitor::default();
    let (_, stats) = download(version, &cache, &server.source(), &monitor).unwrap();
    assert_eq!((stats.downloaded, stats.present), (2, 3));
    let rest = OLDER.len() + LANG.len();
    assert_eq!(stats.bytes, rest as u64);
    let p = monitor.progress();
    assert_eq!((p.stage, p.done, p.total), (Stage::Downloading, rest, rest));
    assert_eq!(server.asked("/client.jar"), 0);
    assert!(import::open(version, &cache).is_some());
}

/// A launcher that fetched the version after Mojang republished a library has the newer
/// one; one that never played it may lack some sounds. With downloads allowed, its files
/// are used and only the rest comes from Mojang; without, it is still not used.
#[test]
fn a_launcher_short_of_some_files_gives_the_rest_and_only_those_are_downloaded() {
    use crate::job::{Error, Event, Request};
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(".minecraft");
    put(&root.join("versions/9.9/9.9.jar"), CLIENT);
    put(&root.join("libraries/org/example/lib/1.0/lib-1.0.jar"), LIB);
    put(
        &root.join("libraries/org/example/older/1.1/older-1.1.jar"),
        b"new",
    );
    let index = server.files.lock().unwrap().bytes["/index.json"].clone();
    put(&root.join("assets/indexes/99.json"), &index);
    // (The objects folder is laid out as the cache's.)
    put(&object(&root, SOUND), SOUND);
    let cache = tmp.path().join("game");
    let mut request = Request {
        version,
        cache: cache.clone(),
        env: Default::default(),
        from: Some(root.clone()),
        // None there: the preparation stops after the files.
        java: Some(tmp.path().join("no-java")),
        exporters: None,
        download: None,
    };

    let err = crate::job::run(&request, &Monitor::default(), &mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err}");
    assert!(import::open(version, &cache).is_none());

    // What it has goes in, and isn't marked complete.
    let found = crate::discover::search_folder(&root, version);
    let partial = crate::discover::partial_install(&found).unwrap();
    let (_, stats) =
        import::import_what_is_there(partial, version, &cache, &Monitor::default()).unwrap();
    assert_eq!(stats.missing, 2);
    assert!(import::open(version, &cache).is_none());

    // Offline: what the launcher has is in, but not marked complete.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/manifest.json", l.local_addr().unwrap())
    };
    request.download = Some(Source {
        manifest: closed,
        ..server.source()
    });
    let err = crate::job::run(&request, &Monitor::default(), &mut |_| {}).unwrap_err();
    assert!(
        matches!(err, Error::Download(DownloadError::Network(_))),
        "{err}"
    );
    assert!(Imported::at(version, &cache).client_jar.is_file());
    assert!(import::open(version, &cache).is_none());

    request.download = Some(server.source());
    let mut told = Vec::new();
    let err = crate::job::run(&request, &Monitor::default(), &mut |e| {
        told.push(match e {
            Event::Using(_) => "using",
            Event::Imported(_, Some(s)) if s.missing == 2 => "imported, 2 missing",
            Event::Imported(..) => "imported",
            Event::Downloaded(_, s) if s.downloaded == 2 => "downloaded 2",
            Event::Downloaded(..) => "downloaded",
            _ => "later",
        })
    })
    .unwrap_err();
    assert!(matches!(err, Error::NoJava(_)), "{err}");
    assert_eq!(told[..3], ["using", "imported, 2 missing", "downloaded 2"]);
    assert!(import::open(version, &cache).is_some());
    for (path, asked) in [
        ("/client.jar", 0),
        ("/libraries/lib-1.0.jar", 0),
        ("/maven/org/example/older/1.0/older-1.0.jar", 1),
    ] {
        assert_eq!(server.asked(path), asked, "{path}");
    }
    let h = sha1_hex(LANG);
    assert_eq!(server.asked(&format!("/resources/{}/{h}", &h[..2])), 1);
    let h = sha1_hex(SOUND);
    assert_eq!(server.asked(&format!("/resources/{}/{h}", &h[..2])), 0);
}

#[test]
fn a_file_that_fails_a_few_times_is_tried_again() {
    let server = Server::start();
    let version = serve_version(&server);
    server
        .files
        .lock()
        .unwrap()
        .fail_first
        .insert("/client.jar".into(), TRIES - 1);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    download(version, &cache, &server.source(), &Monitor::default()).unwrap();
    assert_eq!(server.asked("/client.jar"), TRIES as usize);
}

#[test]
fn a_file_that_keeps_coming_down_wrong_is_not_kept_and_the_rest_is() {
    let server = Server::start();
    let version = serve_version(&server);
    server
        .files
        .lock()
        .unwrap()
        .corrupt
        .push("/client.jar".into());
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    let monitor = Monitor::default();
    let err = download(version, &cache, &server.source(), &monitor).unwrap_err();
    assert!(matches!(err, DownloadError::Mismatch { .. }), "{err}");
    let imported = Imported::at(version, &cache);
    assert!(!imported.client_jar.exists());
    assert!(!imported.dir.join("client.jar.partial").exists());
    assert!(import::open(version, &cache).is_none());
    // What it took back of the failed tries: never more than the good files.
    assert!(monitor.progress().done <= (LIB.len() + OLDER.len() + SOUND.len() + LANG.len()));
}

#[test]
fn no_server_is_a_network_error_and_a_details_change_is_a_metadata_one() {
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    // Nothing listens on this port any more.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/manifest.json", l.local_addr().unwrap())
    };
    let source = Source {
        manifest: closed,
        ..server.source()
    };
    let err = download(version, &cache, &source, &Monitor::default()).unwrap_err();
    assert!(matches!(err, DownloadError::Network(_)), "{err}");

    // Mojang's details naming another jar than the pinned one: nothing is downloaded.
    let mut other = *version;
    other.client_jar.sha1 = "0000000000000000000000000000000000000000";
    let err = download(&other, &cache, &server.source(), &Monitor::default()).unwrap_err();
    assert!(matches!(err, DownloadError::Metadata(_)), "{err}");
    assert_eq!(server.asked("/client.jar"), 0);
}

#[test]
fn a_stopped_download_says_so() {
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let monitor = Monitor::default();
    monitor.cancel();
    let err = download(
        version,
        &tmp.path().join("game"),
        &server.source(),
        &monitor,
    )
    .unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled), "{err}");
}

/// A runtime made up for the test, served as Mojang serves one for this computer.
fn serve_runtime(server: &Server) -> Option<JavaRequirement> {
    let platform = crate::runtime::platform()?;
    let b = &server.base;
    let java: &[u8] = b"#!/bin/sh\necho java\n";
    let lib: &[u8] = b"a shared library";
    let mut files = format!(
        r#""bin": {{"type": "directory"}},
        "bin/java": {{"type": "file", "executable": true, "downloads": {{"raw":
            {{"sha1": "{}", "size": {}, "url": "{b}/rt/java"}}}}}},
        "lib/libjava.so": {{"type": "file", "executable": false, "downloads": {{"raw":
            {{"sha1": "{}", "size": {}, "url": "{b}/rt/lib"}}}}}}"#,
        sha1_hex(java),
        java.len(),
        sha1_hex(lib),
        lib.len()
    );
    if cfg!(unix) {
        files.push_str(
            r#", "legal/java.base/LICENSE": {"type": "link", "target": "../../lib/libjava.so"}"#,
        );
    }
    let manifest = format!(r#"{{"files": {{{files}}}}}"#);
    let list = format!(
        r#"{{"{platform}": {{"java-runtime-test": [{{"manifest":
            {{"sha1": "{}", "size": {}, "url": "{b}/rt/manifest.json"}}}}]}}}}"#,
        sha1_hex(manifest.as_bytes()),
        manifest.len()
    );
    server.put("/runtimes.json", list.into_bytes());
    server.put("/rt/manifest.json", manifest.into_bytes());
    server.put("/rt/java", java.to_vec());
    server.put("/rt/lib", lib.to_vec());
    Some(JavaRequirement {
        component: "java-runtime-test",
        major: 25,
    })
}

#[test]
fn the_runtime_lands_with_its_programs_runnable_and_its_links() {
    let server = Server::start();
    let Some(req) = serve_runtime(&server) else {
        return; // Mojang has no runtime for this computer.
    };
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    assert_eq!(crate::runtime::installed(&cache, &req), None);
    let monitor = Monitor::default();
    let dir = crate::runtime::download(&req, &cache, &server.source(), &monitor).unwrap();
    assert_eq!(crate::runtime::installed(&cache, &req), Some(dir.clone()));
    assert_eq!(monitor.progress().stage, Stage::Runtime);
    let java = dir.join("bin/java");
    assert!(java.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode(&java) & 0o111, 0o111);
        assert_eq!(mode(&dir.join("lib/libjava.so")) & 0o111, 0);
        let link = dir.join("legal/java.base/LICENSE");
        assert_eq!(std::fs::read(&link).unwrap(), b"a shared library");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    // Again: nothing is downloaded, and the link is left as it is.
    crate::runtime::download(&req, &cache, &server.source(), &Monitor::default()).unwrap();
    assert_eq!(server.asked("/rt/java"), 1);
}

#[test]
fn a_runtime_naming_a_file_outside_its_folder_is_refused() {
    let server = Server::start();
    let Some(req) = serve_runtime(&server) else {
        return;
    };
    let platform = crate::runtime::platform().unwrap();
    let manifest = br#"{"files": {"../escape": {"type": "directory"}}}"#.to_vec();
    let list = format!(
        r#"{{"{platform}": {{"java-runtime-test": [{{"manifest":
            {{"sha1": "{}", "url": "{}/rt/manifest.json"}}}}]}}}}"#,
        sha1_hex(&manifest),
        server.base
    );
    server.put("/runtimes.json", list.into_bytes());
    server.put("/rt/manifest.json", manifest);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("game");
    let err =
        crate::runtime::download(&req, &cache, &server.source(), &Monitor::default()).unwrap_err();
    assert!(matches!(err, DownloadError::Metadata(_)), "{err}");
    assert!(!cache.join("runtime/escape").exists());
}

/// A launcher whose files are all there, some of them damaged.
fn launcher(root: &Path, server: &Server, lib: &[u8], sound: &[u8]) {
    put(&root.join("versions/9.9/9.9.jar"), CLIENT);
    put(&root.join("libraries/org/example/lib/1.0/lib-1.0.jar"), lib);
    put(
        &root.join("libraries/org/example/older/1.0/older-1.0.jar"),
        OLDER,
    );
    let index = server.files.lock().unwrap().bytes["/index.json"].clone();
    put(&root.join("assets/indexes/99.json"), &index);
    put(&object(root, SOUND), sound);
    put(&object(root, LANG), LANG);
}

/// A library and a sound of the right names and wrong bytes (the library of the right
/// size too): the download brings those two, and only those.
#[test]
fn a_launchers_damaged_files_are_downloaded_instead() {
    use crate::job::{Error, Request};
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(".minecraft");
    let bad_lib = vec![b'x'; LIB.len()];
    launcher(&root, &server, &bad_lib, b"a so");
    let cache = tmp.path().join("game");
    let mut request = Request {
        version,
        cache: cache.clone(),
        env: Default::default(),
        from: Some(root.clone()),
        java: Some(tmp.path().join("no-java")),
        exporters: None,
        download: None,
    };
    // Without downloads there is nothing to replace them with.
    let err = crate::job::run(&request, &Monitor::default(), &mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::Import(_)), "{err}");
    assert!(import::open(version, &cache).is_none());

    request.download = Some(server.source());
    let err = crate::job::run(&request, &Monitor::default(), &mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::NoJava(_)), "{err}");
    let imported = import::open(version, &cache).expect("the import is complete");
    let lib = imported.libraries.join("org/example/lib/1.0/lib-1.0.jar");
    assert_eq!(std::fs::read(lib).unwrap(), LIB);
    assert_eq!(std::fs::read(object(&cache, SOUND)).unwrap(), SOUND);
    let of = |b: &[u8]| {
        let h = sha1_hex(b);
        server.asked(&format!("/resources/{}/{h}", &h[..2]))
    };
    assert_eq!((of(SOUND), of(LANG)), (1, 0));
    assert_eq!(server.asked("/libraries/lib-1.0.jar"), 1);
    assert_eq!(server.asked("/client.jar"), 0);
    // The launcher's own files are left as they are.
    assert_eq!(std::fs::read(object(&root, SOUND)).unwrap(), b"a so");

    // The library alone.
    let root = tmp.path().join("other");
    launcher(&root, &server, &bad_lib, SOUND);
    let cache = tmp.path().join("other-game");
    let found = crate::discover::search_folder(&root, version);
    let install = crate::discover::first_install(&found).unwrap();
    let (_, stats) =
        import::import_what_is_there(install, version, &cache, &Monitor::default()).unwrap();
    assert_eq!(stats.missing, 1);
    assert!(import::open(version, &cache).is_none());
}

/// Without downloads, the next launcher's files are used where the first's are damaged.
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn the_next_launcher_is_used_where_the_first_ones_files_are_damaged() {
    use crate::discover::{Env, default_roots};
    use crate::job::{Error, Event, Request};
    let server = Server::start();
    let version = serve_version(&server);
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        home: Some(tmp.path().join("home")),
        ..Default::default()
    };
    // The official launcher's folder, and its Flatpak's.
    let roots = default_roots(&env);
    launcher(&roots[0].1, &server, LIB, b"a so");
    launcher(&roots[1].1, &server, LIB, SOUND);
    let cache = tmp.path().join("game");
    let request = Request {
        version,
        cache: cache.clone(),
        env,
        from: None,
        java: Some(tmp.path().join("no-java")),
        exporters: None,
        download: None,
    };
    let mut used = Vec::new();
    let err = crate::job::run(&request, &Monitor::default(), &mut |e| {
        if let Event::Using(i) = e {
            used.push(i.root.clone());
        }
    })
    .unwrap_err();
    assert!(matches!(err, Error::NoJava(_)), "{err}");
    assert_eq!(used, [roots[0].1.clone(), roots[1].1.clone()]);
    assert!(import::open(version, &cache).is_some());
}
