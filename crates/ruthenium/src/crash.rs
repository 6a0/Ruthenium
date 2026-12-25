//! What is left of a crash: a report in the data folder's `crash-reports`, as the game
//! keeps its own, and a dialog when the client can't go on. The reports stay on this
//! computer.
//!
//! A panic is a bug. On the main thread it ends the client; the game thread's ends the
//! session, and a meshing thread's costs one section.

use std::error::Error;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The folder's name, as vanilla's.
const FOLDER: &str = "crash-reports";
/// Panics written down in one run at most: a thread that breaks at every job would
/// otherwise fill the disk.
const MOST: u32 = 10;

static STATE: Mutex<State> = Mutex::new(State {
    folder: None,
    graphics: None,
    file: None,
    written: 0,
});

#[derive(Debug)]
struct State {
    /// Where the reports go; none are written before it is known.
    folder: Option<PathBuf>,
    /// The graphics card and its driver.
    graphics: Option<String>,
    /// This run's report.
    file: Option<PathBuf>,
    written: u32,
}

impl State {
    /// Adds `text` to the run's report, which starts with what the client runs on.
    /// `ends`: it ends the client or the session, and is written however many came before.
    fn add(&mut self, text: &str, ends: bool) -> std::io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        if self.written >= MOST && !ends {
            return Ok(());
        }
        let mut whole = String::new();
        let file = match &self.file {
            Some(f) => f.clone(),
            None => {
                std::fs::create_dir_all(folder)?;
                let _ = write!(
                    whole,
                    "---- Ruthenium crash report ----\n\nRuthenium {}, {} {}\nGraphics: {}\n",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    self.graphics.as_deref().unwrap_or("not started"),
                );
                folder.join(format!("crash-{}-ruthenium.txt", stamp()))
            }
        };
        whole.push_str(text);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)?
            .write_all(whole.as_bytes())?;
        self.file = Some(file);
        self.written += 1;
        Ok(())
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The time for a report's name, as in vanilla's (`Util.FILENAME_DATE_TIME_FORMATTER`).
fn stamp() -> String {
    ruthenium_platform::local_now().map_or_else(
        || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            since.map_or(0, |d| d.as_secs()).to_string()
        },
        |t| {
            format!(
                "{:04}-{:02}-{:02}_{:02}.{:02}.{:02}",
                t.year, t.month, t.day, t.hour, t.minute, t.second
            )
        },
    )
}

/// From now on a panic, on any thread, is written down as well as printed.
pub fn install(started: Instant) {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print(info);
        // (Nothing here may panic: that would end the process.)
        let thread = std::thread::current();
        let text = format!(
            "\n{}, {} s after the start, on the thread \"{}\":\n{info}\n\n{}\n",
            stamp(),
            started.elapsed().as_secs(),
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture(),
        );
        let mut s = state();
        let ends = matches!(thread.name(), Some("main" | "game"));
        let said = match s.add(&text, ends) {
            Ok(()) => s.file.as_ref().map(|f| f.display().to_string()),
            Err(e) => Some(format!("not written: {e}")),
        };
        drop(s);
        if let Some(said) = said {
            let _ = writeln!(std::io::stderr(), "[ruthenium] crash report: {said}");
        }
    }));
}

/// Where Ruthenium keeps its data: the reports go into a folder there.
pub fn set_data_dir(dir: &Path) {
    state().folder = Some(dir.join(FOLDER));
}

/// What draws the game, for the report.
pub fn set_graphics(graphics: String) {
    state().graphics = Some(graphics);
}

/// This run's report, if there is one.
pub fn report() -> Option<PathBuf> {
    state().file.clone()
}

/// Why the client stopped by itself.
#[derive(Debug)]
pub enum Stopped {
    /// It couldn't go on, for this reason.
    Error(Box<dyn Error>),
    /// A panic on the main thread.
    Broke,
}

impl Stopped {
    /// The dialog's title and text. `running`: the window was up and the menus were
    /// there, so what the player had set is saved.
    fn message(&self, running: bool, report: Option<&Path>) -> (&'static str, String) {
        let (title, ended, saved) = if running {
            (
                "Ruthenium has stopped",
                "had to close",
                " Your settings are saved.",
            )
        } else {
            ("Ruthenium can't start", "couldn't start", "")
        };
        let mut text = match self {
            Stopped::Error(e) if device_lost(e.as_ref()) => format!(
                "The graphics driver stopped responding, so Ruthenium {ended}.{saved}\n\nIf this keeps happening, updating your graphics driver may help."
            ),
            Stopped::Error(e) => {
                format!("Ruthenium ran into a problem and {ended}.{saved}\n\n{e}")
            }
            Stopped::Broke => format!("Ruthenium ran into a problem and {ended}.{saved}"),
        };
        if let Some(r) = report {
            let _ = write!(
                text,
                "\n\nWhat happened is written down in\n{}",
                r.display()
            );
        }
        (title, text)
    }

    /// Says so in the system's dialog; when none can show (no display), the log has said
    /// it already.
    pub fn tell(&self, running: bool) {
        let (title, text) = self.message(running, report().as_deref());
        if let Err(e) = ruthenium_platform::show_error(title, &text) {
            eprintln!("ruthenium: no dialog to say so: {e}");
        }
    }
}

fn device_lost(e: &(dyn Error + 'static)) -> bool {
    use ruthenium_gpu::{Error as Gpu, vk};
    matches!(
        e.downcast_ref::<Gpu>(),
        Some(Gpu::Vk {
            result: vk::Result::ERROR_DEVICE_LOST,
            ..
        })
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ruthenium-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// One report a run, with what the client runs on at its top once, and no more than
    /// so many panics in it.
    #[test]
    fn a_runs_panics_go_into_one_report() {
        let dir = folder("crash");
        let mut s = State {
            folder: None,
            graphics: Some("A card".into()),
            file: None,
            written: 0,
        };
        // (The folder isn't known yet.)
        s.add("too early\n", true).unwrap();
        assert_eq!((s.written, &s.file), (0, &None));
        s.folder = Some(dir.join(FOLDER));
        for i in 0..MOST + 3 {
            s.add(&format!("panic {i}.\n"), false).unwrap();
        }
        s.add("the end.\n", true).unwrap();
        let files: Vec<_> = std::fs::read_dir(dir.join(FOLDER)).unwrap().collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(s.file.unwrap()).unwrap();
        assert!(text.starts_with("---- Ruthenium crash report ----\n"));
        assert_eq!(text.matches("Graphics: A card\n").count(), 1);
        assert_eq!(text.matches("panic ").count(), MOST as usize, "{text}");
        assert!(text.contains("panic 0.") && !text.contains("too early"));
        assert!(text.ends_with("the end.\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_dialog_says_what_happened_in_plain_words() {
        let lost = || {
            Stopped::Error(Box::new(ruthenium_gpu::Error::Vk {
                call: "vkQueueSubmit2",
                result: ruthenium_gpu::vk::Result::ERROR_DEVICE_LOST,
            }))
        };
        let (title, text) = lost().message(true, None);
        assert_eq!(title, "Ruthenium has stopped");
        assert!(text.starts_with("The graphics driver stopped responding"));
        assert!(text.contains("Your settings are saved.") && !text.contains("vk"));
        // Nothing was up yet: nothing is said of settings.
        let (title, text) = Stopped::Error("no such file".into()).message(false, None);
        assert_eq!(title, "Ruthenium can't start");
        assert!(text.ends_with("no such file") && !text.contains("settings"));
        let (_, text) = Stopped::Broke.message(true, Some(Path::new("crash-1.txt")));
        assert!(text.ends_with("crash-1.txt"), "{text}");
    }
}
