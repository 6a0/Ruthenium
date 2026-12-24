//! The whole preparation as one job: find the game files and import them (or download
//! them, if allowed and no launcher has them), then run the Java steps.
//!
//! [`run`] does it on the calling thread, telling the caller what it finds (the
//! `ruthenium prepare` command). [`Job`] runs it on a thread of its own for the client,
//! which reads the progress each frame and can stop it. What a stopped or failed job had
//! finished is kept, so the next one carries on from there.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use crate::datagen::{self, StepError};
use crate::discover::{self, Candidate, Env, Install, Launcher};
use crate::download::{self, DownloadError, DownloadStats, Source};
use crate::exporters::{self, Bundle};
use crate::import::{self, ImportError, ImportStats, Imported};
use crate::java::{self, Java, NoJava};
use crate::runtime;
use crate::version::GameVersion;

/// What a job is busy with, in order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Looking through the launchers' folders.
    #[default]
    Searching,
    /// Downloading the game files from Mojang; counted in bytes.
    Downloading,
    /// Importing the game files; counted.
    GameFiles,
    /// Downloading Mojang's Java runtime; counted in bytes.
    Runtime,
    /// Mojang's data generator.
    Reports,
    /// Ruthenium's exporters.
    Exports,
}

/// How far a job is. `total` is 0 for a stage that cannot be counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: usize,
    pub total: usize,
    /// The launcher the files come from, once one is chosen.
    pub from: Option<Launcher>,
}

/// Shared between a job and whoever watches it.
#[derive(Debug, Default)]
pub struct Monitor {
    cancelled: AtomicBool,
    progress: Mutex<Progress>,
}

impl Monitor {
    /// Asks the job to stop. It does so between two files, or by ending its Java process.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn progress(&self) -> Progress {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn begin(&self, stage: Stage, total: usize) {
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        *progress = Progress {
            stage,
            done: 0,
            total,
            from: progress.from,
        };
    }

    fn using(&self, launcher: Launcher) {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .from = Some(launcher);
    }

    /// Counts `n` more done (bytes, while downloading).
    pub(crate) fn add(&self, n: usize) {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .done += n;
    }

    /// Takes back `n` counted for a try that failed.
    pub(crate) fn take_back(&self, n: usize) {
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.done = progress.done.saturating_sub(n);
    }

    pub(crate) fn advance(&self) {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .done += 1;
    }
}

/// What to prepare, and from where.
#[derive(Debug, Clone)]
pub struct Request {
    pub version: &'static GameVersion,
    /// Where the import goes (`<data folder>/game`).
    pub cache: PathBuf,
    /// Where the launchers' usual folders are.
    pub env: Env,
    /// Look in this folder instead.
    pub from: Option<PathBuf>,
    /// Use this Java instead of looking for one.
    pub java: Option<PathBuf>,
    /// Use this exporter bundle instead of the build's own.
    pub exporters: Option<PathBuf>,
    /// Where to download the game files from when no launcher has them (and no folder
    /// was given). Only for a player known to own the game: the client asks for it once
    /// signed in. None: never download.
    pub download: Option<Source>,
}

/// What [`run`] tells its caller as it goes.
#[derive(Debug)]
pub enum Event<'a> {
    /// The install the files (or the Java runtime) come from.
    Using(&'a Install),
    /// The game files are in place; no statistics when they already were.
    Imported(&'a Imported, Option<ImportStats>),
    /// The game files were downloaded.
    Downloaded(&'a Imported, DownloadStats),
    /// Mojang's Java runtime was downloaded here.
    Runtime(&'a std::path::Path),
    Java(&'a Java),
    /// The reports are in place, and whether the generator had to run.
    Reports(bool),
    /// The exports are in place, and whether the exporters had to run.
    Exports(&'a Bundle, bool),
}

#[derive(Debug)]
pub enum Error {
    /// No verified install; every folder searched, with the reason it was not used.
    NotFound(Vec<Candidate>),
    Import(ImportError),
    Download(DownloadError),
    NoJava(NoJava),
    Reports(StepError),
    /// This build carries no exporter bundle and found none (a development build).
    NoExporters,
    Exports(StepError),
    /// The exporters ran, but what they wrote cannot be read.
    Unreadable(String),
    /// The job was asked to stop.
    Cancelled,
    /// The job's thread panicked.
    Panicked,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(_) => f.write_str("no verified Minecraft install found"),
            Error::Import(e) => write!(f, "Import failed: {e}"),
            Error::Download(e) => write!(f, "Download failed: {e}"),
            Error::NoJava(e) => write!(f, "{e}"),
            Error::Reports(e) => write!(f, "Data generator failed: {e}"),
            Error::NoExporters => write!(f, "no {} found", exporters::BUNDLE_NAME),
            Error::Exports(e) => write!(f, "Exporters failed: {e}"),
            Error::Unreadable(e) => write!(f, "Exports are unreadable: {e}"),
            Error::Cancelled => f.write_str("cancelled"),
            Error::Panicked => f.write_str("the preparation stopped unexpectedly"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ImportError> for Error {
    fn from(e: ImportError) -> Self {
        match e {
            ImportError::Cancelled => Error::Cancelled,
            e => Error::Import(e),
        }
    }
}

impl From<DownloadError> for Error {
    fn from(e: DownloadError) -> Self {
        match e {
            DownloadError::Cancelled => Error::Cancelled,
            e => Error::Download(e),
        }
    }
}

fn step_error(wrap: fn(StepError) -> Error) -> impl Fn(StepError) -> Error {
    move |e| match e {
        StepError::Cancelled => Error::Cancelled,
        e => wrap(e),
    }
}

/// The finished preparation, if there is nothing left to do for this build.
pub fn prepared(request: &Request) -> Option<Imported> {
    let imported = import::open(request.version, &request.cache)?;
    let bundle = Bundle::find(request.exporters.as_deref())?;
    (datagen::is_current(&imported) && exporters::is_current(&imported, &bundle))
        .then_some(imported)
}

/// Brings the preparation up to date, doing only what is missing. Launchers are searched
/// only for files or a Java runtime that are needed, and Java starts only for a step that
/// is out of date.
pub fn run(
    request: &Request,
    monitor: &Monitor,
    tell: &mut dyn FnMut(Event<'_>),
) -> Result<Imported, Error> {
    let go_on = || match monitor.is_cancelled() {
        true => Err(Error::Cancelled),
        false => Ok(()),
    };
    let version = request.version;
    let bundle = Bundle::find(request.exporters.as_deref());
    let out_of_date = |imported: &Imported| {
        (
            !datagen::is_current(imported),
            bundle
                .as_ref()
                .is_some_and(|b| !exporters::is_current(imported, b)),
        )
    };

    monitor.begin(Stage::Searching, 0);
    let opened = import::open(version, &request.cache);
    let found = match opened.as_ref().map(out_of_date) {
        Some((false, false)) => Vec::new(),
        _ => match &request.from {
            Some(folder) => discover::search_folder(folder, version),
            None => discover::search(&discover::default_roots(&request.env), version),
        },
    };
    go_on()?;
    // With downloads allowed, a launcher short of some files still gives what it has.
    let mut install = discover::first_install(&found).or_else(|| {
        request
            .download
            .as_ref()
            .and_then(|_| discover::partial_install(&found))
    });
    if let Some(install) = install {
        tell(Event::Using(install));
    }

    let imported = match (opened, install) {
        (Some(imported), _) => {
            tell(Event::Imported(&imported, None));
            imported
        }
        (None, Some(first)) => match &request.download {
            None => {
                // One launcher's files may be damaged or incomplete where the next's are not.
                let mut others = found
                    .iter()
                    .filter_map(|c| c.outcome.as_ref().ok())
                    .filter(|&other| !std::ptr::eq(other, first));
                let mut using = first;
                let mut failed = None;
                let (imported, stats) = loop {
                    match import::import(using, version, &request.cache, monitor) {
                        Ok(done) => break done,
                        Err(ImportError::Cancelled) => return Err(Error::Cancelled),
                        Err(e) => {
                            eprintln!("[ruthenium] {}: {e}", using.client_jar.display());
                            let first_error = failed.take().unwrap_or(e);
                            let Some(next) = others.next() else {
                                return Err(first_error.into());
                            };
                            failed = Some(first_error);
                            using = next;
                            tell(Event::Using(next));
                        }
                    }
                };
                install = Some(using);
                tell(Event::Imported(&imported, Some(stats)));
                imported
            }
            // What the launcher lacks comes from Mojang; the rest is its.
            Some(source) => {
                let (imported, stats) =
                    import::import_what_is_there(first, version, &request.cache, monitor)?;
                tell(Event::Imported(&imported, Some(stats)));
                if stats.missing == 0 {
                    imported
                } else {
                    go_on()?;
                    let (imported, stats) =
                        download::download(version, &request.cache, source, monitor)?;
                    tell(Event::Downloaded(&imported, stats));
                    imported
                }
            }
        },
        (None, None) => match request.download.as_ref().filter(|_| request.from.is_none()) {
            Some(source) => {
                let (imported, stats) =
                    download::download(version, &request.cache, source, monitor)?;
                tell(Event::Downloaded(&imported, stats));
                imported
            }
            None => return Err(Error::NotFound(found)),
        },
    };

    let (need_reports, need_exports) = out_of_date(&imported);
    let java = if need_reports || need_exports {
        go_on()?;
        let own = runtime::installed(&request.cache, &version.java);
        let found = java::find_java(
            install,
            &version.java,
            request.java.as_deref(),
            own.as_deref(),
        );
        // No Java will do: Mojang's runtime, if downloads are allowed and Mojang has one.
        let download = request
            .download
            .as_ref()
            .filter(|_| request.java.is_none() && runtime::platform().is_some());
        let java = match (found, download) {
            (Ok(java), _) => java,
            (Err(_), Some(source)) => {
                let dir = runtime::download(&version.java, &request.cache, source, monitor)?;
                tell(Event::Runtime(&dir));
                java::find_java(None, &version.java, None, Some(&dir)).map_err(Error::NoJava)?
            }
            (Err(no), None) => return Err(Error::NoJava(no)),
        };
        tell(Event::Java(&java));
        Some(java)
    } else {
        None
    };

    if let Some(java) = java.as_ref().filter(|_| need_reports) {
        go_on()?;
        monitor.begin(Stage::Reports, 0);
        datagen::run_reports(java, &imported, monitor).map_err(step_error(Error::Reports))?;
    }
    tell(Event::Reports(need_reports));

    let bundle = bundle.ok_or(Error::NoExporters)?;
    if let Some(java) = java.as_ref().filter(|_| need_exports) {
        go_on()?;
        monitor.begin(Stage::Exports, 0);
        exporters::run(java, &imported, &bundle, monitor).map_err(step_error(Error::Exports))?;
    }
    std::fs::read(exporters::exports_dir(&imported).join(exporters::ENTITY_DIMENSIONS))
        .map_err(|e| e.to_string())
        .and_then(|b| exporters::read_entity_types(&b))
        .map_err(Error::Unreadable)?;
    tell(Event::Exports(&bundle, need_exports));
    Ok(imported)
}

/// A preparation on a thread of its own. Dropping it stops it and waits for that, so no
/// Java process outlives the client.
#[derive(Debug)]
pub struct Job {
    monitor: Arc<Monitor>,
    thread: Option<JoinHandle<Result<Imported, Error>>>,
}

impl Job {
    pub fn start(request: Request) -> io::Result<Job> {
        let monitor = Arc::new(Monitor::default());
        let shared = monitor.clone();
        let thread = std::thread::Builder::new()
            .name("prepare".into())
            .spawn(move || {
                run(&request, &shared, &mut |event| {
                    if let Event::Using(install) = event {
                        shared.using(install.launcher);
                    }
                })
            })?;
        Ok(Job {
            monitor,
            thread: Some(thread),
        })
    }

    pub fn progress(&self) -> Progress {
        self.monitor.progress()
    }

    /// Asks the job to stop; [`Job::poll`] then reports [`Error::Cancelled`], or the
    /// result when it was just done.
    pub fn cancel(&self) {
        self.monitor.cancel();
    }

    /// The result, once, when the job has ended. Never waits.
    pub fn poll(&mut self) -> Option<Result<Imported, Error>> {
        let thread = self.thread.take_if(|t| t.is_finished())?;
        Some(thread.join().unwrap_or(Err(Error::Panicked)))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.monitor.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
