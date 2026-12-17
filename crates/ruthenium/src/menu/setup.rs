//! The first-run setup in the menus: the preparation runs as a [`Job`] while the setup
//! screen shows how far it is, and what to do when it can't go on.

use std::path::PathBuf;
use std::time::Instant;

use ruthenium_prepare::discover::{Candidate, Launcher, Rejection};
use ruthenium_prepare::job::{Error, Job, Progress, Request, Stage};
use ruthenium_ui::modern::{SetupButton, SetupView};

/// Where each stage takes the logo's fill: from, to. Sign-in will come before the files
/// (up to the first stage's start).
const SEARCHING: f32 = 0.14;
const GAME_FILES: (f32, f32) = (0.14, 0.62);
const REPORTS: (f32, f32) = (0.62, 0.84);
const EXPORTS: (f32, f32) = (0.84, 0.98);
/// Seconds an uncounted stage is expected to take: its fill nears its end over this.
const UNCOUNTED: f32 = 4.0;
/// Seconds the full logo shows before the title comes in around it.
const HOLD: f32 = 0.35;

#[derive(Debug)]
enum State {
    Working {
        /// Cancel was pressed; the job is stopping.
        stopping: bool,
    },
    Paused,
    NotFound(Vec<Candidate>),
    NoJava,
    Failed(String),
    Done(Instant),
}

/// What the client must do for a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    ChooseFolder,
    Quit,
}

/// See the module docs.
#[derive(Debug)]
pub struct Setup {
    request: Request,
    job: Option<Job>,
    state: State,
    /// The stage last seen, since when.
    stage: (Stage, Instant),
    progress: Progress,
    /// The fill shown last, kept when the work stops.
    fill: f32,
}

impl Setup {
    /// Starts preparing what `request` asks for.
    pub fn start(request: Request) -> Setup {
        let mut setup = Setup {
            request,
            job: None,
            state: State::Paused,
            stage: (Stage::Searching, Instant::now()),
            progress: Progress::default(),
            fill: SEARCHING,
        };
        setup.run();
        setup
    }

    fn run(&mut self) {
        // (A job still stopping is waited for here, a moment.)
        self.job = None;
        self.progress = Progress::default();
        self.stage = (Stage::Searching, Instant::now());
        self.state = match Job::start(self.request.clone()) {
            Ok(job) => {
                self.job = Some(job);
                State::Working { stopping: false }
            }
            Err(e) => State::Failed(format!("no thread for the preparation: {e}")),
        };
    }

    /// Takes in how far the job is, or how it ended.
    pub fn poll(&mut self, now: Instant) {
        let Some(job) = &mut self.job else { return };
        match job.poll() {
            None => {
                let progress = job.progress();
                if progress.stage != self.stage.0 {
                    self.stage = (progress.stage, now);
                }
                self.progress = progress;
                self.fill = self.fill.max(working_fill(progress, now - self.stage.1));
            }
            Some(result) => {
                self.job = None;
                self.state = match result {
                    Ok(_) => State::Done(now),
                    Err(Error::Cancelled) => State::Paused,
                    Err(Error::NotFound(candidates)) => State::NotFound(candidates),
                    Err(Error::NoJava(e)) => {
                        eprintln!("[ruthenium] setup: {e}");
                        State::NoJava
                    }
                    Err(e) => {
                        eprintln!("[ruthenium] setup: {e}");
                        State::Failed(e.to_string())
                    }
                };
            }
        }
    }

    /// How full the logo is.
    pub fn fill(&self) -> f32 {
        match self.state {
            State::Done(_) => 1.0,
            _ => self.fill,
        }
    }

    /// Done, and the full logo has shown for a moment.
    pub fn finished(&self, now: Instant) -> bool {
        matches!(self.state, State::Done(at) if (now - at).as_secs_f32() >= HOLD)
    }

    /// Carries out a button: the client does what is returned.
    pub fn press(&mut self, button: SetupButton) -> Option<Ask> {
        match button {
            SetupButton::Cancel => {
                if let (Some(job), State::Working { stopping }) = (&self.job, &mut self.state) {
                    job.cancel();
                    *stopping = true;
                }
                None
            }
            SetupButton::Continue | SetupButton::TryAgain => {
                self.run();
                None
            }
            SetupButton::ChooseFolder => Some(Ask::ChooseFolder),
            SetupButton::Quit => Some(Ask::Quit),
        }
    }

    /// Escape: stops the work, as Cancel does.
    pub fn escape(&mut self) {
        if matches!(self.state, State::Working { stopping: false }) {
            self.press(SetupButton::Cancel);
        }
    }

    /// Looks for the game files in `folder` from now on, and tries again.
    pub fn use_folder(&mut self, folder: PathBuf) {
        self.request.from = Some(folder);
        self.run();
    }

    /// Where the folder picker starts.
    pub fn folder_hint(&self) -> Option<PathBuf> {
        self.request
            .from
            .clone()
            .or_else(|| self.request.env.home.clone())
    }

    /// What the screen says.
    pub fn view(&self) -> SetupView {
        let id = self.request.version.id;
        let mut view = SetupView::default();
        match &self.state {
            State::Working { stopping } => {
                view.working = !stopping;
                if !stopping {
                    view.buttons = vec![SetupButton::Cancel];
                }
                match self.progress.stage {
                    Stage::Searching => {
                        view.heading = format!("Looking for Minecraft {id}");
                        view.lines = vec!["In your launchers' folders".into()];
                    }
                    Stage::GameFiles => {
                        view.heading = "Getting the game files".into();
                        view.lines = vec![match self.progress.from {
                            Some(l) => format!("Using the ones from {}", l.name()),
                            None => "Checking them".into(),
                        }];
                    }
                    Stage::Reports | Stage::Exports => {
                        view.heading = format!("Preparing Minecraft {id}");
                        let what = if self.progress.stage == Stage::Reports {
                            "Reading blocks and items"
                        } else {
                            "Reading shapes, models and animations"
                        };
                        view.lines = vec![what.into(), "This happens once".into()];
                    }
                }
            }
            State::Done(_) => {
                view.heading = format!("Preparing Minecraft {id}");
                view.lines = vec!["Done".into()];
            }
            State::Paused => {
                view.heading = "Setup is paused".into();
                view.lines = vec!["What's already done is kept.".into()];
                view.buttons = vec![SetupButton::Continue, SetupButton::Quit];
                view.primary = true;
            }
            State::NotFound(candidates) => {
                view.heading = "Where is your launcher?".into();
                view.lines = vec![format!(
                    "Play Minecraft {id} once in your launcher, or choose its folder."
                )];
                view.list = launcher_rows(candidates, id);
                view.buttons = vec![
                    SetupButton::ChooseFolder,
                    SetupButton::TryAgain,
                    SetupButton::Quit,
                ];
                view.primary = true;
            }
            State::NoJava => {
                view.heading = "Couldn't prepare the game".into();
                view.lines = vec![
                    format!("Open Minecraft {id} once in the Minecraft Launcher,"),
                    "then try again.".into(),
                ];
                view.buttons = vec![SetupButton::TryAgain, SetupButton::Quit];
                view.primary = true;
            }
            State::Failed(why) => {
                view.heading = "Couldn't prepare the game".into();
                view.lines = vec!["The game files are fine. Trying again usually works.".into()];
                view.buttons = vec![SetupButton::TryAgain, SetupButton::Quit];
                view.primary = true;
                view.footnote = Some(short(why, 90));
            }
        }
        view
    }
}

/// The fill while the job is at `p`, `in_stage` into its stage.
fn working_fill(p: Progress, in_stage: std::time::Duration) -> f32 {
    let between = |(from, to): (f32, f32), k: f32| from + (to - from) * k.clamp(0.0, 1.0);
    let waited = 1.0 - (-in_stage.as_secs_f32() / UNCOUNTED).exp();
    match p.stage {
        Stage::Searching => SEARCHING,
        Stage::GameFiles if p.total > 0 => between(GAME_FILES, p.done as f32 / p.total as f32),
        Stage::GameFiles => GAME_FILES.0,
        Stage::Reports => between(REPORTS, waited),
        Stage::Exports => between(EXPORTS, waited),
    }
}

/// One row per launcher: its name, and what was found where it keeps its files (the best
/// of its folders).
fn launcher_rows(candidates: &[Candidate], id: &str) -> Vec<(String, String)> {
    let rank = |r: &Rejection| match r {
        Rejection::NotFound => 0,
        Rejection::Io { .. } => 1,
        Rejection::NoClientJar => 2,
        _ => 3,
    };
    let mut rows = Vec::new();
    for launcher in Launcher::ALL {
        let best = candidates
            .iter()
            .filter(|c| c.launcher == launcher)
            .filter_map(|c| c.outcome.as_ref().err())
            .max_by_key(|r| rank(r));
        let note = match best {
            None | Some(Rejection::NotFound) => "Not found".to_owned(),
            Some(Rejection::NoClientJar) => format!("No {id}"),
            Some(Rejection::NoAssetIndex(_)) => format!("Play {id} once"),
            Some(Rejection::ClientJarMismatch { .. }) => format!("{id} is modified"),
            Some(Rejection::AssetIndexMismatch { .. } | Rejection::MissingLibraries(_)) => {
                "Files missing".to_owned()
            }
            Some(Rejection::Io { .. }) => "Can't read it".to_owned(),
        };
        rows.push((launcher.name().to_owned(), note));
    }
    rows
}

/// `s` cut to `max` characters with an ellipsis.
fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_fill_goes_up_through_the_stages_and_never_past_the_last() {
        let at = |stage, done, total| Progress {
            stage,
            done,
            total,
            from: None,
        };
        let zero = Duration::ZERO;
        let long = Duration::from_secs(600);
        let fills = [
            working_fill(at(Stage::Searching, 0, 0), zero),
            working_fill(at(Stage::GameFiles, 0, 10), zero),
            working_fill(at(Stage::GameFiles, 5, 10), zero),
            working_fill(at(Stage::GameFiles, 10, 10), zero),
            working_fill(at(Stage::Reports, 0, 0), zero),
            working_fill(at(Stage::Reports, 0, 0), long),
            working_fill(at(Stage::Exports, 0, 0), zero),
            working_fill(at(Stage::Exports, 0, 0), long),
        ];
        assert!(fills.windows(2).all(|w| w[0] <= w[1]), "{fills:?}");
        assert_eq!(fills[2], 0.38);
        assert!(fills[7] <= EXPORTS.1 && fills[7] > 0.97);
    }

    #[test]
    fn every_launcher_gets_a_row_with_its_best_folder() {
        let c = |launcher, outcome| Candidate {
            launcher,
            root: PathBuf::from("/x"),
            outcome: Err(outcome),
        };
        let rows = launcher_rows(
            &[
                c(Launcher::Official, Rejection::NotFound),
                c(Launcher::Official, Rejection::NoClientJar),
                c(Launcher::Prism, Rejection::NoAssetIndex(PathBuf::new())),
            ],
            "26.3",
        );
        assert_eq!(rows.len(), Launcher::ALL.len());
        assert_eq!(rows[0], ("Minecraft Launcher".into(), "No 26.3".into()));
        assert_eq!(rows[1], ("Prism Launcher".into(), "Play 26.3 once".into()));
        assert_eq!(rows[2].1, "Not found");
    }

    #[test]
    fn long_reasons_are_cut() {
        assert_eq!(short("abc", 5), "abc");
        assert_eq!(short("abcdefgh", 5), "abcd…");
    }
}
