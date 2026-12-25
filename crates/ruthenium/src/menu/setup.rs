//! The first-run setup in the menus: installing first when the downloaded program was
//! started ([`crate::install`]), signing in when there is no account (so the game is known
//! to be owned), then the preparation runs as a [`Job`] while the setup screen shows how
//! far it is, and what to do when it can't go on.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruthenium_auth::AuthError;
use ruthenium_prepare::discover::{Candidate, Launcher, Rejection};
use ruthenium_prepare::download::DownloadError;
use ruthenium_prepare::job::{Error, Job, Progress, Request, Stage};
use ruthenium_ui::modern::{SetupButton, SetupView};

use crate::account::{Stage as SignInStage, failure_lines};
use crate::install::{Installed, Older, Plan, VERSION};

/// Where each stage takes the logo's fill: from, to. The offer to install shows the logo
/// full; installing empties it, and it fills from there. Signing in comes before the files.
const INSTALLING: f32 = 0.03;
const SIGN_IN: f32 = 0.06;
const SEARCHING: f32 = 0.14;
const GAME_FILES: (f32, f32) = (0.14, 0.62);
const RUNTIME: (f32, f32) = (0.62, 0.68);
const REPORTS: (f32, f32) = (0.68, 0.86);
const EXPORTS: (f32, f32) = (0.86, 0.98);
/// Seconds an uncounted stage is expected to take: its fill nears its end over this.
const UNCOUNTED: f32 = 4.0;
/// Seconds the full logo shows before the title comes in around it.
const HOLD: f32 = 0.35;
/// Installing takes a moment; it shows at least this long, so it doesn't flash.
const INSTALLING_SHOWS: Duration = Duration::from_millis(900);

/// The offer to install, before anything else.
#[derive(Debug, Clone)]
pub struct Offer {
    pub plan: Plan,
    /// The folder it goes in, as the screen says it.
    pub folder: String,
}

/// What installing can add, each a switch on the offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    AppMenu,
    Desktop,
    /// Started outside Downloads: the file goes too, rather than a copy being made.
    RemoveOriginal,
}

impl Choice {
    fn label(self) -> &'static str {
        match self {
            Choice::AppMenu if cfg!(windows) => "Add to Start menu",
            Choice::AppMenu => "Add to app menu",
            Choice::Desktop => "Desktop shortcut",
            Choice::RemoveOriginal => "Delete this file after",
        }
    }
}

#[derive(Debug)]
enum State {
    /// Offering to install (or to update an older version).
    Install,
    Installing {
        since: Instant,
        work: Option<JoinHandle<Result<Installed, String>>>,
    },
    /// Why installing failed.
    InstallFailed(String),
    /// Signing in before anything else: how far (none: not started).
    SignIn(Option<SignInStage>),
    Working {
        /// Cancel was pressed; the job is stopping.
        stopping: bool,
    },
    Paused,
    NotFound(Vec<Candidate>),
    NoJava,
    /// The download couldn't reach Mojang's servers.
    Offline,
    /// Why it failed, and whether the game files were already in place.
    Failed {
        why: String,
        files_fine: bool,
        /// It was the launcher's files: another folder may have better ones.
        from_launcher: bool,
    },
    Done(Instant),
}

/// Bytes a second while downloading, smoothed.
#[derive(Debug, Default)]
struct Speed {
    /// The last count taken, and when.
    sample: Option<(Instant, usize)>,
    per_second: f32,
    /// Seconds measured so far.
    measured: f32,
}

impl Speed {
    fn see(&mut self, now: Instant, done: usize) {
        let Some((at, before)) = self.sample else {
            self.sample = Some((now, done));
            return;
        };
        let dt = (now - at).as_secs_f32();
        if dt < 0.5 {
            return;
        }
        let rate = done.saturating_sub(before) as f32 / dt;
        self.per_second = if self.measured == 0.0 {
            rate
        } else {
            self.per_second + (rate - self.per_second) * 0.3
        };
        self.measured += dt;
        self.sample = Some((now, done));
    }

    /// Seconds left for `remaining` bytes, once there is enough to go by.
    fn left(&self, remaining: usize) -> Option<f32> {
        (self.measured >= 2.0 && self.per_second > 0.0)
            .then_some(remaining as f32 / self.per_second)
    }
}

/// What the client must do for a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    ChooseFolder,
    Quit,
    /// Start signing in, in the browser or with a code.
    SignIn {
        device: bool,
    },
    CancelSignIn,
    /// Open the sign-in page (or the page to enter the code on) again.
    OpenPage,
    CopyCode,
    /// Open where the game is sold.
    GetMinecraft,
}

/// Where Minecraft: Java Edition is sold.
pub const STORE: &str = "https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc";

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
    speed: Speed,
    /// The offer to install, and its switches.
    offer: Option<Offer>,
    choices: Vec<(Choice, bool)>,
    installed: Option<Installed>,
    /// Sign in after installing; the game files were already prepared.
    sign_in: bool,
    prepared: bool,
}

impl Setup {
    /// Prepares what `request` asks for, after signing in if `sign_in`.
    pub fn start(request: Request, sign_in: bool) -> Setup {
        let mut setup = Setup {
            request,
            job: None,
            state: State::SignIn(None),
            stage: (Stage::Searching, Instant::now()),
            progress: Progress::default(),
            fill: if sign_in { SIGN_IN } else { SEARCHING },
            speed: Speed::default(),
            offer: None,
            choices: Vec::new(),
            installed: None,
            sign_in,
            prepared: false,
        };
        if !sign_in {
            setup.run();
        }
        setup
    }

    /// Offers to install first; then signs in if `sign_in` and prepares what `request`
    /// asks for, unless the game files are `prepared` already.
    pub fn install_first(request: Request, sign_in: bool, prepared: bool, offer: Offer) -> Setup {
        let mut choices = Vec::new();
        // An update keeps the shortcuts there are; macOS has the Applications folder.
        if offer.plan.older.is_none() && !cfg!(target_os = "macos") {
            choices.push((Choice::AppMenu, true));
            choices.push((Choice::Desktop, false));
            if !offer.plan.in_downloads {
                choices.push((Choice::RemoveOriginal, false));
            }
        }
        Setup {
            request,
            job: None,
            state: State::Install,
            stage: (Stage::Searching, Instant::now()),
            progress: Progress::default(),
            fill: INSTALLING,
            speed: Speed::default(),
            offer: Some(offer),
            choices,
            installed: None,
            sign_in,
            prepared,
        }
    }

    /// Flips switch `k` of the offer.
    pub fn toggle(&mut self, k: usize) {
        if let (State::Install, Some((_, on))) = (&self.state, self.choices.get_mut(k)) {
            *on = !*on;
        }
    }

    fn chosen(&self, choice: Choice) -> bool {
        self.choices.iter().any(|&(c, on)| c == choice && on)
    }

    /// Installed by this setup: where, and whether the started file went.
    pub fn installed(&self) -> Option<&Installed> {
        self.installed.as_ref()
    }

    fn begin_install(&mut self) {
        let Some(offer) = &self.offer else { return };
        let plan = offer.plan.clone();
        let remove = self.chosen(Choice::RemoveOriginal);
        let shortcuts = crate::install::Wanted {
            menu: self.chosen(Choice::AppMenu),
            desktop: self.chosen(Choice::Desktop),
        };
        self.fill = INSTALLING;
        self.state = match std::thread::Builder::new()
            .name("install".into())
            .spawn(move || crate::install::install(&plan, remove, shortcuts))
        {
            Ok(work) => State::Installing {
                since: Instant::now(),
                work: Some(work),
            },
            Err(e) => State::InstallFailed(format!("no thread to install with: {e}")),
        };
    }

    /// Installed or not, on to signing in and the game files.
    fn after_install(&mut self, now: Instant) {
        if self.prepared {
            self.state = State::Done(now);
        } else if self.sign_in {
            self.fill = SIGN_IN;
            self.state = State::SignIn(None);
        } else {
            self.run();
        }
    }

    /// Takes in how installing went, once it has shown long enough.
    fn poll_install(&mut self, now: Instant) {
        let State::Installing { since, work } = &mut self.state else {
            return;
        };
        if now < *since + INSTALLING_SHOWS || !work.as_ref().is_some_and(JoinHandle::is_finished) {
            return;
        }
        match work.take().map(JoinHandle::join) {
            Some(Ok(Ok(done))) => {
                eprintln!("[ruthenium] installed at {}", done.at.display());
                self.installed = Some(done);
                self.after_install(now);
            }
            Some(Ok(Err(e))) => {
                eprintln!("[ruthenium] install: {e}");
                self.state = State::InstallFailed(e);
            }
            _ => self.state = State::InstallFailed("installing stopped unexpectedly".into()),
        }
    }

    /// Follows the sign-in on the accounts thread: `stage` is the sign-in in progress, if
    /// any, and `signed_in` whether an account is. Once one is, the game files come next.
    pub fn follow_sign_in(&mut self, stage: Option<&SignInStage>, signed_in: bool) {
        let State::SignIn(shown) = &mut self.state else {
            return;
        };
        match stage {
            Some(s) => {
                if shown.as_ref() != Some(s) {
                    *shown = Some(s.clone());
                }
            }
            None if signed_in => self.run(),
            None => *shown = None,
        }
    }

    fn run(&mut self) {
        // (A job still stopping is waited for here, a moment.)
        self.job = None;
        self.progress = Progress::default();
        self.stage = (Stage::Searching, Instant::now());
        self.fill = self.fill.max(SEARCHING);
        self.speed = Speed::default();
        self.state = match Job::start(self.request.clone()) {
            Ok(job) => {
                self.job = Some(job);
                State::Working { stopping: false }
            }
            Err(e) => State::Failed {
                why: format!("no thread for the preparation: {e}"),
                files_fine: true,
                from_launcher: false,
            },
        };
    }

    /// Takes in how far the job is, or how it ended.
    pub fn poll(&mut self, now: Instant) {
        self.poll_install(now);
        let Some(job) = &mut self.job else { return };
        match job.poll() {
            None => {
                let progress = job.progress();
                if progress.stage != self.stage.0 {
                    self.stage = (progress.stage, now);
                    self.speed = Speed::default();
                }
                self.progress = progress;
                if matches!(progress.stage, Stage::Downloading | Stage::Runtime)
                    && progress.total > 0
                {
                    self.speed.see(now, progress.done);
                }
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
                    Err(Error::Download(DownloadError::Network(e))) => {
                        eprintln!("[ruthenium] setup: the download stopped: {e}");
                        State::Offline
                    }
                    Err(e) => {
                        eprintln!("[ruthenium] setup: {e}");
                        State::Failed {
                            files_fine: !matches!(e, Error::Download(_) | Error::Import(_)),
                            from_launcher: matches!(e, Error::Import(_)),
                            why: e.to_string(),
                        }
                    }
                };
            }
        }
    }

    /// Past signing in: the account chip shows (as the mock-up has it, from the game files
    /// on, through a pause or a failure, into the title screen).
    pub fn shows_account(&self) -> bool {
        !matches!(
            self.state,
            State::Install | State::Installing { .. } | State::InstallFailed(_) | State::SignIn(_)
        )
    }

    /// How full the logo is.
    pub fn fill(&self) -> f32 {
        match self.state {
            State::Done(_) | State::Install => 1.0,
            _ => self.fill,
        }
    }

    /// Done, and the full logo has shown for a moment.
    pub fn finished(&self, now: Instant) -> bool {
        matches!(self.state, State::Done(at) if (now - at).as_secs_f32() >= HOLD)
    }

    /// Carries out a button: the client does what is returned.
    pub fn press(&mut self, button: SetupButton) -> Option<Ask> {
        match (&self.state, button) {
            (State::Install, SetupButton::Install | SetupButton::Update)
            | (State::InstallFailed(_), SetupButton::TryAgain) => {
                self.begin_install();
                return None;
            }
            (State::Install, SetupButton::OpenInstalled) => {
                let to = &self.offer.as_ref()?.plan.to;
                return match crate::install::open_installed(to, None) {
                    Ok(()) => Some(Ask::Quit),
                    Err(e) => {
                        self.state = State::InstallFailed(e);
                        None
                    }
                };
            }
            (State::InstallFailed(_), SetupButton::PlayWithoutInstalling) => {
                self.after_install(Instant::now());
                return None;
            }
            (State::Install | State::InstallFailed(_), SetupButton::Exit | SetupButton::Quit) => {
                return Some(Ask::Quit);
            }
            (State::Install | State::Installing { .. } | State::InstallFailed(_), _) => {
                return None;
            }
            _ => {}
        }
        if let State::SignIn(shown) = &self.state {
            let device = matches!(
                shown,
                Some(
                    SignInStage::Starting { device: true }
                        | SignInStage::Device(_)
                        | SignInStage::Failed { device: true, .. }
                )
            );
            return match button {
                SetupButton::SignIn | SetupButton::UseAnotherAccount => {
                    Some(Ask::SignIn { device: false })
                }
                SetupButton::UseCode => Some(Ask::SignIn { device: true }),
                SetupButton::TryAgain => Some(Ask::SignIn { device }),
                SetupButton::OpenAgain | SetupButton::OpenPage => Some(Ask::OpenPage),
                SetupButton::CopyCode => Some(Ask::CopyCode),
                SetupButton::Cancel | SetupButton::Back => Some(Ask::CancelSignIn),
                SetupButton::GetMinecraft => Some(Ask::GetMinecraft),
                SetupButton::Quit => Some(Ask::Quit),
                SetupButton::Continue
                | SetupButton::ChooseFolder
                | SetupButton::DownloadInstead
                | SetupButton::UseLauncherFiles
                | SetupButton::Install
                | SetupButton::Update
                | SetupButton::OpenInstalled
                | SetupButton::Exit
                | SetupButton::PlayWithoutInstalling => None,
            };
        }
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
            SetupButton::ChooseFolder | SetupButton::UseLauncherFiles => Some(Ask::ChooseFolder),
            SetupButton::DownloadInstead => {
                self.request.from = None;
                self.run();
                None
            }
            SetupButton::Quit => Some(Ask::Quit),
            // (Only while signing in.)
            _ => None,
        }
    }

    /// Escape: stops the work, as Cancel does, or goes back from signing in.
    pub fn escape(&mut self) -> Option<Ask> {
        match self.state {
            State::SignIn(Some(_)) => Some(Ask::CancelSignIn),
            State::Working { stopping: false } => self.press(SetupButton::Cancel),
            _ => None,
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
            State::Install => self.offer_view(&mut view),
            State::Installing { .. } => {
                view.heading = "Installing".into();
                view.working = true;
            }
            State::InstallFailed(why) => {
                view.heading = "Couldn't install Ruthenium".into();
                view.lines = vec!["Trying again usually works.".into()];
                view.buttons = vec![
                    SetupButton::TryAgain,
                    SetupButton::PlayWithoutInstalling,
                    SetupButton::Quit,
                ];
                view.primary = true;
                view.footnote = Some(short(why, 90));
            }
            State::SignIn(stage) => sign_in_view(stage.as_ref(), &mut view),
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
                    // (Java is the game's to the player: its runtime is more game files.)
                    Stage::Downloading | Stage::Runtime => {
                        view.heading = "Downloading the game files".into();
                        let p = self.progress;
                        view.lines = vec![if p.total > 0 {
                            download_line(p.done, p.total, self.speed.left(p.total - p.done))
                        } else {
                            "From Mojang".into()
                        }];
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
            State::Done(_) if self.prepared => view.heading = "Ruthenium is installed".into(),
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
                view.list = launcher_rows(candidates, id);
                // (With downloads, only a folder chosen without the files comes here.)
                let (line, second) = if self.request.download.is_some() {
                    (
                        "Choose its folder, or download the files instead.".to_owned(),
                        SetupButton::DownloadInstead,
                    )
                } else {
                    (
                        format!("Play Minecraft {id} once in your launcher, or choose its folder."),
                        SetupButton::TryAgain,
                    )
                };
                view.lines = vec![line];
                view.buttons = vec![SetupButton::ChooseFolder, second, SetupButton::Quit];
                view.primary = true;
            }
            State::Offline => {
                view.heading = "The download stopped".into();
                view.lines = vec!["Ruthenium can't reach Mojang's servers.".into()];
                let p = self.progress;
                if matches!(p.stage, Stage::Downloading | Stage::Runtime)
                    && p.done > 0
                    && p.total > 0
                {
                    view.lines.push(format!(
                        "{} of {} MB is here and kept.",
                        megabytes(p.done),
                        megabytes(p.total)
                    ));
                }
                view.buttons = vec![
                    SetupButton::TryAgain,
                    SetupButton::UseLauncherFiles,
                    SetupButton::Quit,
                ];
                view.primary = true;
            }
            State::NoJava => {
                view.heading = "Couldn't prepare the game".into();
                // Mojang has no Java runtime for some computers (Linux on ARM): there,
                // Java has to be named.
                view.lines = if ruthenium_prepare::runtime::platform().is_none() {
                    vec![
                        format!(
                            "Ruthenium needs Java {} on this computer.",
                            self.request.version.java.major
                        ),
                        "Install it, then try again.".into(),
                    ]
                } else {
                    vec![
                        format!("Open Minecraft {id} once in the Minecraft Launcher,"),
                        "then try again.".into(),
                    ]
                };
                view.buttons = vec![SetupButton::TryAgain, SetupButton::Quit];
                view.primary = true;
            }
            State::Failed {
                why,
                files_fine,
                from_launcher,
            } => {
                view.heading = "Couldn't prepare the game".into();
                view.lines = vec![if *files_fine {
                    "The game files are fine. Trying again usually works.".into()
                } else if *from_launcher {
                    "The launcher's files couldn't be used.".into()
                } else {
                    "Trying again usually works.".into()
                }];
                view.buttons = vec![SetupButton::TryAgain, SetupButton::Quit];
                if *from_launcher {
                    view.buttons.insert(1, SetupButton::ChooseFolder);
                }
                view.primary = true;
                view.footnote = Some(short(why, 90));
            }
        }
        view
    }
}

impl Setup {
    /// The offer to install: Install with its switches, or Update over an older version.
    fn offer_view(&self, view: &mut SetupView) {
        let Some(offer) = &self.offer else { return };
        view.primary = true;
        match &offer.plan.older {
            None => {
                view.buttons = vec![SetupButton::Install, SetupButton::Exit];
                view.switches = self
                    .choices
                    .iter()
                    .map(|&(c, on)| (c.label().to_owned(), on))
                    .collect();
                view.corners = [
                    Some(format!("Ruthenium {VERSION}")),
                    Some(format!("Installs to {}", offer.folder)),
                ];
            }
            Some(older) => {
                view.heading = "Update Ruthenium?".into();
                view.lines = vec![match older {
                    Older::Version(v) => format!("You have {v}. This file is {VERSION}."),
                    Older::Unknown => {
                        format!("An older version is installed. This file is {VERSION}.")
                    }
                }];
                view.buttons = vec![
                    SetupButton::Update,
                    SetupButton::OpenInstalled,
                    SetupButton::Exit,
                ];
                if let Older::Version(v) = older {
                    view.other_version = Some(v.clone());
                }
            }
        }
    }
}

/// What the screen says while signing in.
fn sign_in_view(stage: Option<&SignInStage>, view: &mut SetupView) {
    let lines = |l: &[&str]| l.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
    match stage {
        None => {
            view.heading = "Sign in with Microsoft".into();
            view.lines = lines(&[
                "Ruthenium checks that you own Minecraft: Java Edition,",
                "then gets the game files.",
            ]);
            view.buttons = vec![SetupButton::SignIn, SetupButton::UseCode];
            view.primary = true;
        }
        Some(SignInStage::Starting { device: false } | SignInStage::Browser { .. }) => {
            view.heading = "Sign in with Microsoft".into();
            view.lines = lines(&[
                "Continue in the browser window that opened.",
                "Ruthenium never sees your password.",
            ]);
            view.buttons = vec![
                SetupButton::OpenAgain,
                SetupButton::UseCode,
                SetupButton::Cancel,
            ];
        }
        Some(SignInStage::Starting { device: true }) => {
            view.heading = "Sign in with a code".into();
            view.lines = lines(&["Getting a code from Microsoft..."]);
            view.buttons = vec![SetupButton::Cancel];
        }
        Some(SignInStage::Device(c)) => {
            view.heading = "Sign in with a code".into();
            view.lines = vec![
                format!(
                    "On any device, go to {}",
                    super::short_url(&c.verification_uri)
                ),
                "and enter this code:".into(),
            ];
            view.code = Some(c.user_code.clone());
            view.buttons = vec![
                SetupButton::OpenPage,
                SetupButton::CopyCode,
                SetupButton::Cancel,
            ];
        }
        Some(SignInStage::Failed {
            error: AuthError::NoProfile,
            ..
        }) => {
            view.heading = "This account doesn't own Minecraft".into();
            view.lines = lines(&[
                "It has no Minecraft: Java Edition. If you bought it",
                "on another account, sign in with that one.",
            ]);
            view.buttons = vec![
                SetupButton::UseAnotherAccount,
                SetupButton::GetMinecraft,
                SetupButton::Quit,
            ];
            view.primary = true;
        }
        Some(SignInStage::Failed { error, .. }) => {
            view.heading = "Couldn't sign in".into();
            view.lines = failure_lines(error);
            view.buttons = vec![SetupButton::TryAgain, SetupButton::Back];
            view.primary = true;
        }
    }
}

/// The fill while the job is at `p`, `in_stage` into its stage.
fn working_fill(p: Progress, in_stage: std::time::Duration) -> f32 {
    let between = |(from, to): (f32, f32), k: f32| from + (to - from) * k.clamp(0.0, 1.0);
    let waited = 1.0 - (-in_stage.as_secs_f32() / UNCOUNTED).exp();
    match p.stage {
        Stage::Searching => SEARCHING,
        Stage::Downloading if p.total > 0 => between(GAME_FILES, p.done as f32 / p.total as f32),
        Stage::Downloading => GAME_FILES.0,
        Stage::GameFiles if p.total > 0 => between(GAME_FILES, p.done as f32 / p.total as f32),
        Stage::GameFiles => GAME_FILES.0,
        Stage::Runtime if p.total > 0 => between(RUNTIME, p.done as f32 / p.total as f32),
        Stage::Runtime => RUNTIME.0,
        Stage::Reports => between(REPORTS, waited),
        Stage::Exports => between(EXPORTS, waited),
    }
}

/// Whole megabytes (decimal, as file managers count them).
fn megabytes(bytes: usize) -> u64 {
    (bytes as f64 / 1e6).round() as u64
}

/// "212 of 598 MB, about 15 seconds left": the time is in steps that don't flicker.
fn download_line(done: usize, total: usize, left: Option<f32>) -> String {
    let count = format!("{} of {} MB", megabytes(done), megabytes(total));
    let Some(s) = left else {
        return count;
    };
    let when = if s < 5.0 {
        "almost done".to_owned()
    } else if s < 55.0 {
        let s = if s <= 10.0 {
            s.ceil()
        } else {
            (s / 5.0).round() * 5.0
        };
        format!("about {s} seconds left")
    } else if s < 90.0 {
        "about a minute left".to_owned()
    } else {
        format!("about {} minutes left", (s / 60.0).round())
    };
    format!("{count}, {when}")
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
            Some(Rejection::AssetIndexMismatch { .. } | Rejection::MissingLibraries { .. }) => {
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
            working_fill(at(Stage::Runtime, 0, 10), zero),
            working_fill(at(Stage::Runtime, 10, 10), zero),
            working_fill(at(Stage::Reports, 0, 0), zero),
            working_fill(at(Stage::Reports, 0, 0), long),
            working_fill(at(Stage::Exports, 0, 0), zero),
            working_fill(at(Stage::Exports, 0, 0), long),
        ];
        assert!(fills.windows(2).all(|w| w[0] <= w[1]), "{fills:?}");
        assert_eq!(fills[2], 0.38);
        let last = *fills.last().unwrap();
        assert!(last <= EXPORTS.1 && last > 0.97);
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
    fn the_download_says_how_much_and_how_long_in_steady_words() {
        assert_eq!(
            download_line(212_400_000, 598_000_000, None),
            "212 of 598 MB"
        );
        let at = |s| download_line(0, 598_000_000, Some(s));
        assert!(at(3.0).ends_with("almost done"));
        assert!(at(7.2).ends_with("about 8 seconds left"));
        assert!(at(16.0).ends_with("about 15 seconds left"));
        assert!(at(70.0).ends_with("about a minute left"));
        assert!(at(400.0).ends_with("about 7 minutes left"));
    }

    #[test]
    fn the_speed_is_known_only_after_a_while_and_follows_the_bytes() {
        let t0 = Instant::now();
        let mut speed = Speed::default();
        for i in 0..=10u32 {
            speed.see(t0 + Duration::from_millis(500) * i, i as usize * 5_000_000);
            if i < 4 {
                assert_eq!(speed.left(100_000_000), None, "{i}");
            }
        }
        // 10 MB a second.
        let left = speed.left(100_000_000).unwrap();
        assert!((left - 10.0).abs() < 0.01, "{left}");
    }

    #[test]
    fn the_runtime_download_reads_as_more_game_files() {
        let request = Request {
            version: ruthenium_prepare::supported_version(),
            cache: PathBuf::from("/nowhere"),
            env: Default::default(),
            from: None,
            java: None,
            exporters: None,
            download: None,
        };
        let mut setup = Setup::start(request, true);
        setup.state = State::Working { stopping: false };
        setup.progress = Progress {
            stage: Stage::Runtime,
            done: 40_000_000,
            total: 116_000_000,
            from: None,
        };
        let view = setup.view();
        assert_eq!(view.heading, "Downloading the game files");
        assert_eq!(view.lines, ["40 of 116 MB"]);
        assert!(!format!("{view:?}").contains("Java"));
    }

    #[test]
    fn the_account_shows_from_the_game_files_on() {
        let tmp = tempfile::tempdir().unwrap();
        let mut setup = Setup::start(request_in(tmp.path()), true);
        assert!(!setup.shows_account());
        let offered = Setup::install_first(
            request_in(tmp.path()),
            true,
            false,
            offer_in(tmp.path(), true, None),
        );
        assert!(!offered.shows_account());
        for state in [
            State::Working { stopping: false },
            State::Paused,
            State::Offline,
            State::NoJava,
            State::Done(Instant::now()),
        ] {
            setup.state = state;
            assert!(setup.shows_account(), "{:?}", setup.state);
        }
    }

    fn offer_in(dir: &std::path::Path, in_downloads: bool, older: Option<Older>) -> Offer {
        let from = dir.join("download");
        crate::install::write_stand_in(&from, 0);
        Offer {
            plan: Plan {
                from,
                to: dir.join("bin").join("ruthenium"),
                in_downloads,
                older,
                preview: false,
                places: crate::install::Places {
                    menu: Some(
                        dir.join("applications")
                            .join("dev.ruthenium.Ruthenium.desktop"),
                    ),
                    desktop: Some(dir.join("Desktop").join("Ruthenium.desktop")),
                    // (Drawing the icons takes seconds in a test build.)
                    icons: None,
                    uninstall_entry: false,
                },
            },
            folder: "~/bin".into(),
        }
    }

    fn request_in(dir: &std::path::Path) -> Request {
        Request {
            version: ruthenium_prepare::supported_version(),
            cache: dir.join("game"),
            env: Default::default(),
            from: Some(dir.join("no-launcher")),
            java: None,
            exporters: None,
            download: None,
        }
    }

    /// Polls until the screen's heading is `heading`.
    fn until(setup: &mut Setup, heading: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while setup.view().heading != heading {
            assert!(Instant::now() < end, "{}", setup.view().heading);
            std::thread::sleep(Duration::from_millis(20));
            setup.poll(Instant::now());
        }
    }

    #[test]
    fn the_offer_installs_then_signs_in_with_the_logo_refilling() {
        let dir = tempfile::tempdir().unwrap();
        let offer = offer_in(dir.path(), false, None);
        let places = offer.plan.places.clone();
        let program = std::fs::read(&offer.plan.from).unwrap();
        let mut setup = Setup::install_first(request_in(dir.path()), true, false, offer);
        let view = setup.view();
        assert_eq!(view.buttons, [SetupButton::Install, SetupButton::Exit]);
        assert_eq!(setup.fill(), 1.0);
        if cfg!(target_os = "macos") {
            assert!(view.switches.is_empty());
        } else {
            let names: Vec<_> = view
                .switches
                .iter()
                .map(|(n, on)| (n.as_str(), *on))
                .collect();
            assert_eq!(
                names[1..],
                [
                    ("Desktop shortcut", false),
                    ("Delete this file after", false)
                ]
            );
            // The original goes too.
            setup.toggle(2);
            assert!(setup.view().switches[2].1);
        }
        assert!(view.corners[1].as_ref().unwrap().ends_with("~/bin"));
        assert_eq!(setup.press(SetupButton::Install), None);
        assert_eq!(setup.view().heading, "Installing");
        assert_eq!(setup.fill(), INSTALLING);
        // Pressing again while it works does nothing.
        assert_eq!(setup.press(SetupButton::Install), None);
        until(&mut setup, "Sign in with Microsoft");
        assert_eq!(setup.fill(), SIGN_IN);
        let done = setup.installed().unwrap();
        assert_eq!(std::fs::read(&done.at).unwrap(), program);
        assert_eq!(done.original_removed, !cfg!(target_os = "macos"));
        // The app menu's switch was on and the desktop's off (Windows makes links instead).
        if cfg!(not(any(windows, target_os = "macos"))) {
            let menu_only = crate::install::Wanted {
                menu: true,
                desktop: false,
            };
            assert_eq!(places.present(), menu_only);
        }
    }

    #[test]
    fn a_failed_install_can_be_tried_again_or_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut offer = offer_in(dir.path(), true, None);
        offer.plan.from = dir.path().join("gone");
        // Prepared already, no sign-in: past the install it is done.
        let mut setup = Setup::install_first(request_in(dir.path()), false, true, offer);
        setup.press(SetupButton::Install);
        until(&mut setup, "Couldn't install Ruthenium");
        assert!(setup.view().footnote.is_some());
        setup.press(SetupButton::TryAgain);
        assert_eq!(setup.view().heading, "Installing");
        until(&mut setup, "Couldn't install Ruthenium");
        setup.press(SetupButton::PlayWithoutInstalling);
        assert!(matches!(setup.state, State::Done(_)));
        assert_eq!(setup.view().heading, "Ruthenium is installed");
        assert_eq!(setup.installed(), None);
    }

    #[test]
    fn launcher_files_that_cannot_be_used_offer_another_folder() {
        let dir = tempfile::tempdir().unwrap();
        let offer = offer_in(dir.path(), false, None);
        let mut setup = Setup::install_first(request_in(dir.path()), false, false, offer);
        let failed = |from_launcher, files_fine| State::Failed {
            why: "damaged".into(),
            files_fine,
            from_launcher,
        };
        setup.state = failed(true, false);
        let view = setup.view();
        let (again, choose, quit) = (
            SetupButton::TryAgain,
            SetupButton::ChooseFolder,
            SetupButton::Quit,
        );
        assert_eq!(view.buttons, [again, choose, quit]);
        assert!(!view.lines[0].contains("fine"), "{:?}", view.lines);
        assert_eq!(setup.press(choose), Some(Ask::ChooseFolder));
        setup.state = failed(false, true);
        assert_eq!(setup.view().buttons, [again, quit]);
    }

    #[test]
    fn an_older_version_is_offered_an_update_without_switches() {
        let dir = tempfile::tempdir().unwrap();
        let offer = offer_in(dir.path(), true, Some(Older::Version("0.9.2".into())));
        let mut setup = Setup::install_first(request_in(dir.path()), false, false, offer);
        let view = setup.view();
        assert_eq!(view.heading, "Update Ruthenium?");
        assert_eq!(
            view.lines,
            [format!("You have 0.9.2. This file is {VERSION}.")]
        );
        assert_eq!(view.other_version.as_deref(), Some("0.9.2"));
        assert!(view.switches.is_empty());
        assert_eq!(setup.press(SetupButton::Exit), Some(Ask::Quit));
        // Not signing in, files not prepared: updated, it looks for them.
        setup.press(SetupButton::Update);
        until(&mut setup, "Where is your launcher?");
    }

    #[test]
    fn long_reasons_are_cut() {
        assert_eq!(short("abc", 5), "abc");
        assert_eq!(short("abcdefgh", 5), "abcd…");
    }
}
