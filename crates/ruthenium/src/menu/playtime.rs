//! All the time the player has spent on each server, for the Playtime module's "All
//! Time Here": kept in `config/playtime.toml` in the data folder, in whole seconds by the
//! server's address as typed (normalised: the host in lower case, the default port left
//! out), so `Mc.Example.org:25565` and `mc.example.org` are one server.
//!
//! Only time in a session's world counts: from the first frame of its world (not the
//! join's and the loading screens), to the moment the session ends, menus and the pause
//! screen over the world included, as on a server the player is still there and
//! vanilla's play time statistic (`Stats.PLAY_TIME`, awarded every tick the player is
//! in the world, `Player.tick`) goes on counting.
//!
//! What the session has added is written about once a minute and when the session ends
//! or the client closes, by a thread, as the disk can take longer than a frame: one write
//! at a time, and the client waits for the last. Each write reads the file again and adds
//! to what it holds, so two clients at once add up instead of undoing each other; the
//! file is written beside itself and moved into place, the last good one kept as
//! `playtime.toml_old`, and a file that cannot be read is replaced by that one (or by
//! nothing) without stopping the game.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long a session's time may go unwritten.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// Where the totals are kept under the data folder.
pub fn playtime_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config").join("playtime.toml")
}

/// The key a server's time is kept under: its address as typed, the host in lower case
/// (an IPv6 host in brackets), with its port unless that is the default.
pub fn server_key(address: &str) -> String {
    let a = ruthenium_net::ServerAddress::parse(address.trim());
    let host = a.host().to_lowercase();
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    if a.port() == ruthenium_net::address::DEFAULT_PORT {
        host
    } else {
        format!("{host}:{}", a.port())
    }
}

/// The totals a file holds, in seconds: `None` for a file that is not TOML. Entries
/// that are not a whole number of seconds are left out.
fn parse(text: &str) -> Option<BTreeMap<String, u64>> {
    let table: toml::Table = text.parse().ok()?;
    let servers = table.get("servers").and_then(toml::Value::as_table);
    Some(
        servers
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), u64::try_from(v.as_integer()?).ok()?)))
            .collect(),
    )
}

fn to_toml(totals: &BTreeMap<String, u64>) -> String {
    let mut servers = toml::Table::new();
    for (k, &v) in totals {
        servers.insert(
            k.clone(),
            toml::Value::Integer(v.min(i64::MAX as u64) as i64),
        );
    }
    let mut table = toml::Table::new();
    table.insert("servers".into(), toml::Value::Table(servers));
    format!(
        "# Time played on each server, in seconds, by its address (Ruthenium's Playtime module).\n{table}"
    )
}

/// What the file holds, else the one before it, else nothing.
fn read(path: &Path) -> BTreeMap<String, u64> {
    let old = path.with_file_name(format!(
        "{}_old",
        path.file_name().map_or_else(
            || "playtime.toml".into(),
            |n| n.to_string_lossy().into_owned()
        )
    ));
    match std::fs::read_to_string(path) {
        Ok(text) => match parse(&text) {
            Some(totals) => return totals,
            None => eprintln!(
                "[ruthenium] {} is not readable TOML; using the one before it",
                path.display()
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("[ruthenium] could not read {}: {e}", path.display()),
    }
    std::fs::read_to_string(&old)
        .ok()
        .and_then(|t| parse(&t))
        .unwrap_or_default()
}

/// Adds `owed` to what the file holds now (another client may have added to it): the
/// new totals, or `None` if they could not be written.
fn add_to(path: &Path, owed: &BTreeMap<String, u64>) -> Option<BTreeMap<String, u64>> {
    let mut totals = read(path);
    for (key, add) in owed {
        let total = totals.entry(key.clone()).or_insert(0);
        *total = total.saturating_add(*add);
    }
    match crate::settings::write_atomically(path, &to_toml(&totals)) {
        Ok(()) => Some(totals),
        Err(e) => {
            eprintln!("[ruthenium] could not save {}: {e}", path.display());
            None
        }
    }
}

/// The session being counted.
#[derive(Debug)]
struct Counted {
    /// Its number (see `Packs::session_number`).
    session: u64,
    key: String,
    /// How much of its time is in the totals or owed to them already.
    saved: Duration,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct PlaytimeBook {
    /// The file (`None`: kept in memory only).
    path: Option<PathBuf>,
    /// The totals as last read or written; `None` until first needed.
    totals: Option<BTreeMap<String, u64>>,
    /// What is not in `totals` yet: being written, or not written for an error, or all
    /// there is without a file.
    owed: BTreeMap<String, u64>,
    /// The write of `owed` under way ([`add_to`]).
    writing: Option<JoinHandle<Option<BTreeMap<String, u64>>>>,
    current: Option<Counted>,
    /// The last session that ended: its time is all counted.
    ended: Option<u64>,
}

impl PlaytimeBook {
    pub(super) fn new(path: Option<PathBuf>) -> PlaytimeBook {
        PlaytimeBook {
            path,
            ..PlaytimeBook::default()
        }
    }

    /// A frame of session `session` on the server at `address` (as typed), which has
    /// been in its world for `played` (`None`: not yet). Writes what it added now and
    /// then; returns all the time on that server.
    pub(super) fn frame(
        &mut self,
        session: u64,
        address: &str,
        played: Option<Duration>,
    ) -> Option<Duration> {
        let played = played.filter(|_| self.ended != Some(session))?;
        if self.current.as_ref().is_none_or(|c| c.session != session) {
            self.current = Some(Counted {
                session,
                key: server_key(address),
                saved: Duration::ZERO,
            });
        }
        // (Read before the first write: after it, what is owed may be in the file.)
        let path = self.path.as_deref();
        self.totals
            .get_or_insert_with(|| path.map(read).unwrap_or_default());
        if self.writing.as_ref().is_some_and(JoinHandle::is_finished) {
            self.written();
        }
        let c = self.current.as_ref()?;
        if played.saturating_sub(c.saved) >= SAVE_EVERY {
            self.save(played);
        }
        let c = self.current.as_ref()?;
        let unsaved = played.saturating_sub(c.saved);
        let of = |all: &BTreeMap<String, u64>| all.get(&c.key).copied().unwrap_or(0);
        let total = self.totals.as_ref().map_or(0, of) + of(&self.owed);
        Some(Duration::from_secs(total) + unsaved)
    }

    /// Takes in the write under way, if there is one, once it is done.
    fn written(&mut self) {
        let Some(writing) = self.writing.take() else {
            return;
        };
        // (Else it is still owed, and goes with the next.)
        if let Ok(Some(totals)) = writing.join() {
            self.totals = Some(totals);
            self.owed.clear();
        }
    }

    /// Begins to write what is owed.
    fn write(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let owed = self.owed.clone();
        let spawned = std::thread::Builder::new()
            .name("playtime".into())
            .spawn(move || add_to(&path, &owed));
        match spawned {
            Ok(w) => self.writing = Some(w),
            Err(e) => eprintln!("[ruthenium] no thread to save the playtime: {e}"),
        }
    }

    /// Writes the whole seconds the session counted has added since the last write,
    /// `played` being its time in the world now.
    pub(super) fn save(&mut self, played: Duration) {
        let Some(c) = &mut self.current else {
            return;
        };
        let add = played.saturating_sub(c.saved).as_secs();
        if add == 0 {
            return;
        }
        c.saved += Duration::from_secs(add);
        let key = c.key.clone();
        // (The write before, as a rule, was done long ago.)
        self.written();
        let owed = self.owed.entry(key).or_insert(0);
        *owed = owed.saturating_add(add);
        self.write();
    }

    /// Waits until what is owed is written (the client closes); what an error kept from
    /// the file is tried once more.
    pub(super) fn finish(&mut self) {
        self.written();
        if let Some(path) = &self.path
            && !self.owed.is_empty()
            && let Some(totals) = add_to(path, &self.owed)
        {
            self.totals = Some(totals);
            self.owed.clear();
        }
    }

    /// The session counted ended with `played` in its world (`None`: it never got
    /// there): what is left is written, and it counts no more.
    pub(super) fn end(&mut self, played: Option<Duration>) {
        if let Some(played) = played {
            self.save(played);
        }
        if let Some(c) = self.current.take() {
            self.ended = Some(c.session);
        }
    }

    /// The session counted, if one is.
    pub(super) fn session(&self) -> Option<u64> {
        self.current.as_ref().map(|c| c.session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_one_server_however_typed() {
        for (typed, key) in [
            ("mc.example.org", "mc.example.org"),
            ("Mc.Example.ORG", "mc.example.org"),
            ("mc.example.org:25565", "mc.example.org"),
            (" mc.example.org ", "mc.example.org"),
            ("mc.example.org:", "mc.example.org"),
            ("mc.example.org:25570", "mc.example.org:25570"),
            ("127.0.0.1:25620", "127.0.0.1:25620"),
            ("[::1]", "[::1]"),
            ("[::1]:25565", "[::1]"),
            ("[::1]:25566", "[::1]:25566"),
            ("[FE80::1]:25566", "[fe80::1]:25566"),
        ] {
            assert_eq!(server_key(typed), key, "{typed:?}");
        }
    }

    #[test]
    fn totals_go_through_the_file_and_survive_a_broken_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = playtime_path(dir.path());
        let mut totals = BTreeMap::new();
        totals.insert("mc.example.org".to_owned(), 3909);
        totals.insert("[::1]:25566".to_owned(), 5);
        totals.insert("we \"quote\" = odd".to_owned(), u64::from(u32::MAX) * 4);
        let text = to_toml(&totals);
        assert_eq!(parse(&text), Some(totals.clone()));
        crate::settings::write_atomically(&path, &text).unwrap();
        assert_eq!(read(&path), totals);
        // Entries that are not whole seconds are left out, the rest kept.
        let odd = "[servers]\n\"a\" = 5\n\"b\" = -3\n\"c\" = \"x\"\n\"d\" = 1.5\n";
        assert_eq!(parse(odd), Some(BTreeMap::from([("a".to_owned(), 5)])));
        assert_eq!(parse(""), Some(BTreeMap::new()));
        assert_eq!(parse("servers = 3"), Some(BTreeMap::new()));
        // A broken file: the one before it is read instead (the last write keeps it).
        crate::settings::write_atomically(&path, "[servers]\n\"x\" = 1\n").unwrap();
        std::fs::write(&path, "[servers\n\0garbage").unwrap();
        assert_eq!(read(&path), totals);
        // Neither readable, or none there: nothing, and no error.
        std::fs::write(path.with_file_name("playtime.toml_old"), [0xFF, 0xFE]).unwrap();
        assert_eq!(read(&path), BTreeMap::new());
        assert_eq!(read(&dir.path().join("none.toml")), BTreeMap::new());
    }

    #[test]
    fn a_session_adds_its_world_time_to_its_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = playtime_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[servers]\n\"mc.example.org\" = 100\n\"other\" = 7\n",
        )
        .unwrap();
        let secs = Duration::from_secs;
        let mut book = PlaytimeBook::new(Some(path.clone()));
        // Joining: nothing until the world shows.
        assert_eq!(book.frame(1, "MC.example.org:25565", None), None);
        assert_eq!(
            book.frame(1, "MC.example.org:25565", Some(secs(0))),
            Some(secs(100))
        );
        assert_eq!(
            book.frame(1, "MC.example.org:25565", Some(secs(59))),
            Some(secs(159))
        );
        // Not written within the minute.
        assert_eq!(
            parse(&std::fs::read_to_string(&path).unwrap()).unwrap()["mc.example.org"],
            100
        );
        // A minute in: written, the other servers kept.
        let shown = book.frame(
            1,
            "MC.example.org:25565",
            Some(Duration::from_millis(61_500)),
        );
        assert_eq!(shown, Some(Duration::from_millis(161_500)));
        book.written();
        let file = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((file["mc.example.org"], file["other"]), (161, 7));
        // Another client adds meanwhile: its time is kept, ours added to it.
        std::fs::write(&path, "[servers]\n\"mc.example.org\" = 1000\n").unwrap();
        book.end(Some(secs(90)));
        book.written();
        let file = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["mc.example.org"], 1029);
        // The session's end counts no more, though its frames go on a moment.
        assert_eq!(book.frame(1, "mc.example.org", Some(secs(200))), None);
        assert_eq!(book.session(), None);
        // The next session (a transfer keeps the address) goes on from the total.
        assert_eq!(
            book.frame(2, "mc.example.org", Some(secs(1))),
            Some(secs(1030))
        );
        book.end(Some(secs(3)));
        book.finish();
        // A new client reads it all back.
        let mut again = PlaytimeBook::new(Some(path.clone()));
        assert_eq!(
            again.frame(5, "mc.example.org", Some(secs(0))),
            Some(secs(1032))
        );
        assert_eq!(
            again.frame(5, "new.example.org", Some(secs(0))),
            Some(secs(1032))
        );
        // (The key is the session's: a session is one server.)
        assert_eq!(
            again.frame(6, "new.example.org", Some(secs(4))),
            Some(secs(4))
        );
        again.end(Some(secs(4)));
        again.finish();
        let file = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["new.example.org"], 4);
        // A session that never reached its world writes nothing.
        let mut none = PlaytimeBook::new(Some(path.clone()));
        none.frame(9, "x.example.org", None);
        none.end(None);
        none.finish();
        assert!(
            !parse(&std::fs::read_to_string(&path).unwrap())
                .unwrap()
                .contains_key("x.example.org")
        );
    }

    fn on_a(path: &Path) -> Option<u64> {
        read(path).get("a").copied()
    }

    #[test]
    fn a_slow_write_is_shown_as_counted_and_the_next_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = playtime_path(dir.path());
        crate::settings::write_atomically(&path, "[servers]\n\"a\" = 100\n").unwrap();
        let secs = Duration::from_secs;
        let mut book = PlaytimeBook::new(Some(path.clone()));
        assert_eq!(book.frame(1, "a", Some(secs(0))), Some(secs(100)));
        // A minute's write that has not come to the file.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        book.current.as_mut().unwrap().saved = secs(60);
        book.owed.insert("a".into(), 60);
        let (to, owed) = (path.clone(), book.owed.clone());
        book.writing = Some(std::thread::spawn(move || {
            wait.recv().unwrap();
            add_to(&to, &owed)
        }));
        for played in [60, 61, 119] {
            let shown = book.frame(1, "a", Some(secs(played)));
            assert_eq!(shown, Some(secs(100 + played)));
        }
        assert!(book.writing.is_some());
        assert_eq!(on_a(&path), Some(100));
        go.send(()).unwrap();
        // The session ends with that write under way: both are in the file, once each.
        book.end(Some(secs(125)));
        book.finish();
        assert_eq!(on_a(&path), Some(225));
        assert!(book.owed.is_empty() && book.writing.is_none());
        assert_eq!(book.frame(2, "a", Some(secs(1))), Some(secs(226)));
        // Nothing owed: closing writes nothing more.
        book.finish();
        assert_eq!(on_a(&path), Some(225));
    }

    #[test]
    fn what_could_not_be_written_goes_with_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = playtime_path(dir.path());
        let secs = Duration::from_secs;
        // A file where the folder should be.
        std::fs::write(path.parent().unwrap(), "").unwrap();
        let mut book = PlaytimeBook::new(Some(path.clone()));
        book.frame(1, "a", Some(secs(0)));
        assert_eq!(book.frame(1, "a", Some(secs(60))), Some(secs(60)));
        book.written();
        assert_eq!(book.frame(1, "a", Some(secs(61))), Some(secs(61)));
        assert_eq!(on_a(&path), None);
        std::fs::remove_file(path.parent().unwrap()).unwrap();
        book.end(Some(secs(70)));
        book.written();
        assert_eq!(on_a(&path), Some(70));
        // Also when nothing comes after it but the client's end.
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path.parent().unwrap(), "").unwrap();
        book.frame(2, "a", Some(secs(0)));
        book.end(Some(secs(5)));
        book.written();
        std::fs::remove_file(path.parent().unwrap()).unwrap();
        book.finish();
        assert_eq!(on_a(&path), Some(5));
        // Without a file the time is kept in memory.
        let mut book = PlaytimeBook::new(None);
        book.frame(1, "a", Some(secs(0)));
        assert_eq!(book.frame(1, "a", Some(secs(60))), Some(secs(60)));
        book.end(Some(secs(90)));
        book.finish();
        assert_eq!(book.frame(2, "a", Some(secs(2))), Some(secs(92)));
    }
}
