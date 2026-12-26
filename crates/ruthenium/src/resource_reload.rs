//! The game's resources made again with the player's own packs and a server's over them
//! (`Minecraft.reloadResourcePacks`: the repository's selection, `DownloadedPackSource`'s
//! packs at the top), on a thread: everything drawn or heard that a pack can change (the world's assets: block,
//! item and GUI atlases, models, block entities, the HUD's font, the sky's, clouds' and
//! weather's pictures; the language; the sound events and files), handed over whole once
//! it is built.
//!
//! Vanilla puts a loading overlay over the game until a reload is done; here the old
//! resources stay in use (and drawn) until the new ones are ready, and are swapped for
//! them at once. A reload that fails (a pack that can't be opened, an atlas that doesn't
//! fit, a builder that panics) changes nothing: the resources in use stay, and the
//! session is told, which recovers as vanilla does.
//!
//! What is never read from a server's pack or the player's: the menus' own fonts, Unifont
//! and pictures (they read vanilla's pack, `game_files::vanilla`), and shaders or post
//! effects of any pack (PLAN D5: nothing reads them). The default skins and the profiles'
//! own pictures (a mannequin's `texture`) are read through the stack, as vanilla reads
//! them. The player's packs are read as a server's are (`Pack::open_local`), with the
//! room of the largest real packs, and their atlases may be as large as the GPU takes.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruthenium_assets::pack_meta::Compatibility;
use ruthenium_assets::{Limits, Pack, Resources};
use ruthenium_audio::SoundFiles;
use ruthenium_render::WorldAssets;

/// Bytes of `lang/en_us.json` read from all server packs together: vanilla's whole file
/// is about 600 KiB, so this leaves room for a server's own strings while a pack's
/// language can't grow the map without end.
pub const MAX_LANG_BYTES: usize = 8 << 20;
/// Entries of the language the server packs may add or change.
pub const MAX_LANG_ENTRIES: usize = 100_000;
/// The largest side of an atlas (blocks, items, the GUI) when a server's packs are in
/// the stack, whatever the GPU takes: its top level is then at most 256 MiB (with mip
/// levels about 340 MiB) on the reload's thread and the GPU, room for 64x packs
/// (vanilla's block atlas is 2048 at 16x). Atlases that don't fit fail the reload, as
/// vanilla's do when the GPU's limit is passed, and the recovery puts back what was.
pub const MAX_SERVER_ATLAS: u32 = 8192;

/// The resources of one reload.
pub struct Reloaded {
    /// The world's drawing assets (when they were asked for).
    pub world: Option<WorldAssets>,
    /// The language chosen (over English) through the stack: server messages, the
    /// HUD's text and the menus'.
    pub lang: Arc<HashMap<String, String>>,
    /// The same with the languages the stack offers.
    pub language: crate::language::Loaded,
    /// The sound events and files through the stack.
    pub sounds: SoundFiles,
    /// How many server packs it has.
    pub packs: usize,
    /// What each server pack says of itself (`pack.description`), lowest first.
    pub descriptions: Vec<serde_json::Value>,
    /// The stack itself, for what reads it later (profiles' own pictures).
    pub resources: Arc<Resources>,
    /// How compatible each server pack is, lowest first (the packs screen lists them).
    pub compatibility: Vec<Compatibility>,
    /// Whether the player's own packs are in it (more than the game's own pack alone).
    pub local: bool,
}

impl std::fmt::Debug for Reloaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reloaded")
            .field("packs", &self.packs)
            .finish_non_exhaustive()
    }
}

/// How long a reload's world assets wait for room in the upload ring or the texture
/// table (`Renderer::install_world` refused them for now) before the reload fails: at
/// least this long, and at least [`INSTALL_ATTEMPTS`] tries. Vanilla uploads a reload's
/// textures at once behind its loading overlay and never waits; here a reload right
/// after another one (a server's packs pushed back to back) can find the ring still full
/// of the first one's pictures, which takes a frame or two to clear.
pub const INSTALL_PATIENCE: Duration = Duration::from_secs(5);
/// Tries (one a frame) a reload's world assets get before [`INSTALL_PATIENCE`] can end
/// them: a stall of the frame loop is not a reason to give up.
pub const INSTALL_ATTEMPTS: u32 = 30;

/// How long a reload's world assets have been waiting for room: they are tried again
/// every frame until they fit, or until they have waited long enough and the reload
/// fails as one whose assets the renderer can't take.
#[derive(Debug, Clone, Copy)]
pub struct InstallRetry {
    since: Instant,
    refused: u32,
    patience: Duration,
    attempts: u32,
}

impl InstallRetry {
    /// The first refusal, at `now`, with [`INSTALL_PATIENCE`] and [`INSTALL_ATTEMPTS`].
    pub fn new(now: Instant) -> InstallRetry {
        InstallRetry::with_patience(now, INSTALL_PATIENCE, INSTALL_ATTEMPTS)
    }

    /// The first refusal, at `now`, giving up only after `patience` and `attempts`
    /// tries (`--exercise-reloads` waits less).
    pub fn with_patience(now: Instant, patience: Duration, attempts: u32) -> InstallRetry {
        InstallRetry {
            since: now,
            refused: 0,
            patience,
            attempts,
        }
    }

    /// An attempt was refused at `now`: whether to try again in a later frame (false:
    /// give up).
    pub fn again(&mut self, now: Instant) -> bool {
        self.refused = self.refused.saturating_add(1);
        self.refused < self.attempts || now.saturating_duration_since(self.since) < self.patience
    }

    /// Attempts refused so far.
    pub fn refused(&self) -> u32 {
        self.refused
    }

    /// How long the assets have waited by `now`.
    pub fn waited(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.since)
    }
}

/// Hands the items of `queue` to `handle` in order, until it hands one back (it has to
/// wait): that one stays first, and the ones behind it wait with it. Reloads are put in
/// place in the order they were asked for, so a later one can never be undone by an
/// earlier one that had to wait.
pub fn in_order<T>(queue: &mut VecDeque<T>, mut handle: impl FnMut(T) -> Option<T>) {
    while let Some(item) = queue.pop_front() {
        if let Some(waiting) = handle(item) {
            queue.push_front(waiting);
            return;
        }
    }
}

/// The largest side of an atlas a reload builds: the GPU's, and with server packs in
/// the stack at most [`MAX_SERVER_ATLAS`].
pub fn atlas_limit(max_texture: u32, server_packs: usize) -> u32 {
    if server_packs == 0 {
        max_texture
    } else {
        max_texture.min(MAX_SERVER_ATLAS)
    }
}

/// Opens a server's downloaded pack as one whose every byte is hostile (a reload opens
/// its packs together, in `open_server_packs`, to share one budget).
#[cfg(test)]
fn open_server_pack(path: &Path) -> Result<Pack, String> {
    Pack::open_untrusted(path, &Limits::untrusted()).map_err(|e| e.to_string())
}

/// Whether a downloaded file is a pack that can be loaded (`readPackMetadata`), for the
/// session's check when a reload starts.
pub fn is_loadable(path: &Path) -> bool {
    // Only pack.mcmeta is read here (no directory walk, no filter compiled); a pack that
    // passes and is still refused when the reload opens it fails as the reload.
    match Pack::check_untrusted(path, &Limits::untrusted()).map_err(|e| e.to_string()) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[server packs] {e}");
            false
        }
    }
}

/// Opens a reload's server packs, sharing one untrusted [`Budget`] (bytes, texels, and
/// `cancel`) across all of them so 16 server packs cannot multiply the per-load budgets.
fn open_server_packs(
    packs: &[(u128, PathBuf)],
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<Pack>, String> {
    let budget = Arc::new(ruthenium_assets::limits::Budget::default());
    budget.cancel_with(cancel.clone());
    let mut opened = Vec::with_capacity(packs.len());
    for (id, path) in packs {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let pack = Pack::open_untrusted_with(path, &Limits::untrusted(), budget.clone())
            .map_err(|e| format!("pack {id:032x}: {e}"))?;
        opened.push(pack);
    }
    Ok(opened)
}

/// The player's packs of a stack, opened (`None`: the game's own), lowest first: each
/// with a budget of its own for the load and the load's cancel flag.
fn open_local_packs(
    local: &[crate::local_packs::StackEntry],
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<Option<Pack>>, String> {
    let mut opened = Vec::with_capacity(local.len());
    for entry in local {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let Some(path) = &entry.path else {
            opened.push(None);
            continue;
        };
        let budget = Arc::new(ruthenium_assets::limits::Budget::default());
        budget.cancel_with(cancel.clone());
        let pack = Pack::open_local(path, &Limits::local(), budget)
            .map_err(|e| format!("pack {}: {e}", entry.id))?;
        opened.push(Some(pack));
    }
    Ok(opened)
}

/// How compatible a server's downloaded pack is (its `pack.mcmeta` read again, small).
fn server_compatibility(path: &Path) -> Compatibility {
    let limits = Limits {
        entry_bytes: Limits::untrusted().mcmeta_bytes,
        ..Limits::untrusted()
    };
    ruthenium_assets::zip::Zip::read_one_untrusted(path, "pack.mcmeta", &limits)
        .ok()
        .flatten()
        .and_then(|b| ruthenium_assets::pack_meta::read_listing(&b).ok())
        .map_or(Compatibility::Unknown, |l| l.compatibility)
}

/// Builds the resources of `game` with `packs` (lowest first) over vanilla's.
/// `max_texture`: the largest texture the GPU takes; `world`: whether to build the
/// world's assets too.
/// `cancel` is looked at between the stages, and given to every server pack, whose
/// builders look at it inside their loops (Agent U's `Pack::cancel_with`): once it is
/// set, the build gives up, and what a stopped stage returned (partly built) is dropped.
pub fn build(
    game: &Path,
    packs: &[(u128, PathBuf)],
    max_texture: u32,
    world: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Reloaded, String> {
    build_stack(
        game,
        &[],
        packs,
        ruthenium_assets::lang::DEFAULT_CODE,
        max_texture,
        world,
        cancel,
    )
}

/// [`build`] with the player's packs `local` (lowest first, the game's own among them; empty:
/// the game's own alone) under the server's, in `language` (its code).
pub fn build_stack(
    game: &Path,
    local: &[crate::local_packs::StackEntry],
    packs: &[(u128, PathBuf)],
    language: &str,
    max_texture: u32,
    world: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Reloaded, String> {
    let go_on = || {
        if cancel.load(Ordering::Relaxed) {
            Err("cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    let started = Instant::now();
    let local_opened = open_local_packs(local, cancel)?;
    let opened = open_server_packs(packs, cancel)?;
    let descriptions = opened
        .iter()
        .map(|p| p.description().cloned().unwrap_or_default())
        .collect();
    let compatibility = packs.iter().map(|(_, p)| server_compatibility(p)).collect();
    let has_local = local_opened.iter().any(Option::is_some);
    let resources = crate::game_files::with_packs(game, local_opened, opened)?;
    let max_texture = atlas_limit(max_texture, packs.len());
    go_on()?;
    let language = crate::language::load(&resources, language, packs.len());
    go_on()?;
    let sounds = SoundFiles::new(resources.clone());
    go_on()?;
    let world = if world {
        Some(crate::join::load_world_assets_from(
            game,
            &resources,
            max_texture,
            cancel,
        )?)
    } else {
        None
    };
    eprintln!(
        "[ruthenium] resources with {} pack(s) of the player's and {} server pack(s) built in {:.0?}",
        local.iter().filter(|e| e.path.is_some()).count(),
        packs.len(),
        started.elapsed()
    );
    Ok(Reloaded {
        world,
        lang: language.lang.clone(),
        language,
        sounds,
        packs: packs.len(),
        descriptions,
        resources,
        compatibility,
        local: has_local,
    })
}

/// F3 + S (`TextureManager.dumpAllSheets`): the atlases of the player's packs `local`
/// and the server's `packs` over the game's, made again as a reload makes them, written
/// to `dir` as vanilla's `TextureAtlas.dumpContents` writes them: each mip level as
/// `<id>_<level>.png` and the sprites' places as `<id>.txt`, the id being the atlas
/// texture's with `/` and `:` as `_` (`Identifier.toDebugFileName`). The atlases
/// in use are not read back from the GPU: an animated sprite shows its first frame.
pub fn debug_dump_atlases(
    game: &Path,
    local: &[crate::local_packs::StackEntry],
    packs: &[(u128, PathBuf)],
    dir: &Path,
) -> Result<usize, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    let local_opened = open_local_packs(local, &cancel)?;
    let opened = open_server_packs(packs, &cancel)?;
    let resources = crate::game_files::with_packs(game, local_opened, opened)?;
    let options = ruthenium_assets::atlas::AtlasOptions {
        max_size: atlas_limit(
            ruthenium_assets::atlas::AtlasOptions::default().max_size,
            packs.len(),
        ),
        ..Default::default()
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut written = 0;
    for atlas in ruthenium_assets::atlas::build_all(&resources, &options) {
        let atlas = atlas.map_err(|e| format!("{e}"))?;
        let name = format!("minecraft:{}", atlas.def.texture).replace(['/', ':'], "_");
        for (level, image) in atlas.levels.iter().enumerate() {
            let path = dir.join(format!("{name}_{level}.png"));
            std::fs::write(&path, image.encode_png())
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let path = dir.join(format!("{name}.txt"));
        std::fs::write(&path, atlas.dump_index())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        written += 1;
    }
    Ok(written)
}

/// A reload asked for, and who asked (the session's number, for its answer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The server's packs, lowest first.
    pub packs: Vec<(u128, PathBuf)>,
    pub session: u64,
    /// The player's packs under them, lowest first (the game's own among them).
    pub local: crate::local_packs::LocalStack,
    /// Made again even where the resources in use are of these packs (F3+T, a change in
    /// the packs folder): vanilla makes them again whenever asked.
    pub force: bool,
    /// The language to read (its code; the game's chosen one, set as the reload starts).
    pub language: String,
}

impl Request {
    /// The packs `packs` of session `session` over the player's `local`.
    pub fn new(
        packs: Vec<(u128, PathBuf)>,
        session: u64,
        local: crate::local_packs::LocalStack,
    ) -> Request {
        Request {
            packs,
            session,
            local,
            force: false,
            language: ruthenium_assets::lang::DEFAULT_CODE.to_owned(),
        }
    }
}

impl Request {
    /// This reload of the client's own stands in for a session's not yet over: it is
    /// made with that one's server packs, and answers it.
    pub fn take_over(&mut self, theirs: Request) {
        self.packs = theirs.packs;
        self.session = theirs.session;
        self.force |= theirs.force;
    }
}

/// The least time between two reloads a server asks for (vanilla: none): pushes and
/// pops can ask for one again and again, and each builds every atlas and model anew.
/// Those asked for meanwhile wait, and only the newest is made.
pub const MIN_RELOAD_INTERVAL: Duration = Duration::from_secs(3);
/// A reload still building after this long is given up (as failed, which the session
/// recovers from); its thread stops at its next stage.
pub const RELOAD_DEADLINE: Duration = Duration::from_secs(60);

/// Why a reload that was overtaken by a newer one comes back.
pub const OVERTAKEN: &str = "overtaken by a newer reload";
/// Why a reload of a session that is over comes back.
pub const SESSION_OVER: &str = "its session is over";

/// Whether a reload's failure is only that it wasn't needed any more: overtaken by a
/// newer reload, or of a session that is over (its build didn't fail).
pub fn superseded(error: &str) -> bool {
    error == OVERTAKEN || error == SESSION_OVER
}

/// What builds a reload ([`build`], or a stand-in in tests).
type Build = Arc<
    dyn Fn(&Path, &Request, u32, bool, &Arc<AtomicBool>) -> Result<Reloaded, String> + Send + Sync,
>;

/// The reload under way.
struct Running {
    request: Request,
    handle: JoinHandle<Result<Reloaded, String>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

/// Makes one reload at a time, on one thread at a time (a reload given up runs on until
/// its next stage, and the next waits for it). One asked for meanwhile waits (the
/// newest only); one a
/// server asked for starts at least [`MIN_RELOAD_INTERVAL`] after the last such one; a
/// reload overtaken by a newer one, cancelled with its session, or past
/// [`RELOAD_DEADLINE`] is not applied, and its request comes back as failed, for an
/// answer. Requests of session 0 are the client's own (a first world, the way back to
/// vanilla's after a session): they don't wait for the interval.
pub struct Reloader {
    game: Option<PathBuf>,
    world: bool,
    build: Build,
    running: Option<Running>,
    /// A reload given up whose thread has yet to stop (told to, at its next stage): no
    /// other starts until it has, so given-up builds can't pile up.
    abandoned: Option<JoinHandle<Result<Reloaded, String>>>,
    next: Option<Request>,
    last_server_start: Option<Instant>,
    answers: VecDeque<(Request, Result<Reloaded, String>)>,
    min_interval: Duration,
    deadline: Duration,
}

impl std::fmt::Debug for Reloader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reloader")
            .field("running", &self.running.as_ref().map(|r| &r.request))
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl Reloader {
    /// A reloader that builds with `build` and these times (tests).
    #[cfg(test)]
    fn with_build(build: Build, min_interval: Duration, deadline: Duration) -> Reloader {
        Reloader {
            build,
            min_interval,
            deadline,
            ..Reloader::new(Some(PathBuf::from("/nowhere")), false)
        }
    }

    /// `world`: whether reloads build the world's assets (a window draws them).
    pub fn new(game: Option<PathBuf>, world: bool) -> Reloader {
        Reloader {
            game,
            world,
            build: Arc::new(|game, r: &Request, max, world, cancel| {
                build_stack(game, &r.local, &r.packs, &r.language, max, world, cancel)
            }),
            running: None,
            abandoned: None,
            next: None,
            last_server_start: None,
            answers: VecDeque::new(),
            min_interval: MIN_RELOAD_INTERVAL,
            deadline: RELOAD_DEADLINE,
        }
    }

    /// Asks for the resources with `request`'s packs; `max_texture` as [`build`]'s.
    ///
    /// The client's own (F3+T, a change of packs or language) while a session's is under
    /// way or waits takes that one's place ([`Request::take_over`]): one build with both
    /// changes, whose end is the answer the session waits for. Told that its own was
    /// overtaken, the session would tell the server its packs had failed.
    pub fn request(&mut self, mut request: Request, max_texture: u32) {
        if request.session == 0 {
            if self.next.as_ref().is_some_and(|r| r.session != 0) {
                if let Some(theirs) = self.next.take() {
                    request.take_over(theirs);
                }
            } else if self.next.is_none()
                && self
                    .running
                    .as_ref()
                    .is_some_and(|r| r.request.session != 0)
                && let Some(r) = self.running.take()
            {
                r.cancel.store(true, Ordering::Relaxed);
                self.abandoned = Some(r.handle);
                request.take_over(r.request);
            }
            if request.session != 0 {
                // (The player asked: not one more of the server's, to be kept waiting.)
                self.last_server_start = None;
            }
        }
        if let Some(old) = self.next.replace(request) {
            self.answers.push_back((old, Err(OVERTAKEN.into())));
        }
        self.pump(max_texture);
    }

    /// Starts the waiting reload, if nothing runs and the interval allows.
    fn pump(&mut self, max_texture: u32) {
        let Some(next) = &self.next else { return };
        if self.running.is_some()
            || self.abandoned.is_some()
            || next.session != 0
                && self
                    .last_server_start
                    .is_some_and(|t| t.elapsed() < self.min_interval)
        {
            return;
        }
        let Some(request) = self.next.take() else {
            return;
        };
        let Some(game) = self.game.clone() else {
            eprintln!("[ruthenium] no game files to reload resources from");
            self.answers
                .push_back((request, Err("no game files".into())));
            return;
        };
        if request.session != 0 {
            self.last_server_start = Some(Instant::now());
        }
        let (asked, world, build) = (request.clone(), self.world, self.build.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        match std::thread::Builder::new()
            .name("resource-reload".into())
            .spawn(move || build(&game, &asked, max_texture, world, &flag))
        {
            Ok(handle) => {
                self.running = Some(Running {
                    request,
                    handle,
                    cancel,
                    started: Instant::now(),
                })
            }
            Err(e) => {
                eprintln!("[ruthenium] no thread for the reload: {e}");
                self.answers
                    .push_back((request, Err(format!("no thread: {e}"))));
            }
        }
    }

    /// Whether the client's own resources (its request, no server packs: the player's
    /// packs over vanilla's) are being built or wait to be.
    pub fn vanilla_pending(&self) -> bool {
        let vanilla = |r: &Request| r.session == 0 && r.packs.is_empty();
        self.running.as_ref().is_some_and(|r| vanilla(&r.request))
            || self.next.as_ref().is_some_and(vanilla)
    }

    /// Whether a reload is under way or waiting.
    pub fn busy(&self) -> bool {
        self.running.is_some() || self.next.is_some()
    }

    /// The session `session` is over: its reload under way stops at its next stage and
    /// is not applied, any already-finished answer from it is dropped so it can never be
    /// applied to a later session, and one of its waiting is dropped (both come back as
    /// failed).
    pub fn cancel_session(&mut self, session: u64, max_texture: u32) {
        // Purge any completed results already queued for the ended session.
        self.answers.retain(|(r, _)| r.session != session);
        if session != 0 {
            // Don't let the previous server's reload interval delay the next server.
            self.last_server_start = None;
        }
        if self.next.as_ref().is_some_and(|r| r.session == session)
            && let Some(r) = self.next.take()
        {
            self.answers.push_back((r, Err(SESSION_OVER.into())));
        }
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.request.session == session)
            && let Some(r) = self.running.take()
        {
            r.cancel.store(true, Ordering::Relaxed);
            self.abandoned = Some(r.handle);
            self.answers
                .push_back((r.request, Err(SESSION_OVER.into())));
        }
        self.pump(max_texture);
    }

    /// The packs of session `from` went on into session `to` (a transfer in play keeps
    /// them): its reloads, under way, waiting or ended and not yet taken, are `to`'s now,
    /// for `to` to hear how they went.
    pub fn move_session(&mut self, from: u64, to: u64) {
        let moved = |r: &mut Request| {
            if r.session == from {
                r.session = to;
            }
        };
        if let Some(r) = &mut self.running {
            moved(&mut r.request);
        }
        if let Some(r) = &mut self.next {
            moved(r);
        }
        for (r, _) in &mut self.answers {
            moved(r);
        }
    }

    /// A reload that has ended: its request and what it built (`Err`: it failed, and
    /// nothing changes).
    pub fn poll(&mut self, max_texture: u32) -> Option<(Request, Result<Reloaded, String>)> {
        if self.abandoned.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(h) = self.abandoned.take()
        {
            // What it built, if anything, is let go of with it.
            let _ = h.join();
        }
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.started.elapsed() >= self.deadline)
            && let Some(r) = self.running.take()
        {
            r.cancel.store(true, Ordering::Relaxed);
            self.abandoned = Some(r.handle);
            eprintln!(
                "[ruthenium] the resource reload took longer than {:.0?}: given up",
                self.deadline
            );
            self.answers
                .push_back((r.request, Err("it took too long".into())));
        }
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.handle.is_finished())
            && let Some(r) = self.running.take()
        {
            let result = r
                .handle
                .join()
                .unwrap_or_else(|_| Err("the reload's thread panicked".into()));
            let result = if self.next.is_some() {
                Err(OVERTAKEN.into())
            } else {
                result
            };
            self.answers.push_back((r.request, result));
        }
        self.pump(max_texture);
        self.answers.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_zip::zip as zip_bytes;
    use ruthenium_assets::Id;

    #[test]
    fn a_waiting_reload_holds_back_the_ones_after_it() {
        let mut queue: VecDeque<(u32, bool)> = [(1, false), (2, true), (3, false)].into();
        let mut seen = Vec::new();
        in_order(&mut queue, |(n, wait)| {
            seen.push(n);
            wait.then_some((n, false))
        });
        assert_eq!(seen, [1, 2]);
        assert_eq!(queue, [(2, false), (3, false)]);
        in_order(&mut queue, |(n, _)| {
            seen.push(n);
            None
        });
        assert_eq!(seen, [1, 2, 2, 3]);
        assert!(queue.is_empty());
    }

    #[test]
    fn refused_assets_wait_for_both_the_time_and_the_tries() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        // Fast frames: the time runs out last.
        let mut r = InstallRetry::with_patience(start, ms(100), 3);
        for i in 0..20 {
            assert!(r.again(start + ms(i)), "try {i} within the time");
        }
        assert!(!r.again(start + ms(100)));
        assert_eq!(r.refused(), 21);
        // A stall: the time is up after one try, but the tries aren't.
        let mut r = InstallRetry::with_patience(start, ms(100), 3);
        assert!(r.again(start + ms(500)));
        assert!(r.again(start + ms(600)));
        assert!(!r.again(start + ms(700)));
        assert_eq!(r.waited(start + ms(700)), ms(700));
        // A clock that goes backwards counts no time.
        let mut r = InstallRetry::with_patience(start + ms(10), ms(100), 1);
        assert!(r.again(start));
    }

    #[test]
    fn reloads_wait_a_bounded_while_for_room() {
        let start = Instant::now();
        let mut r = InstallRetry::new(start);
        let mut frames = 0;
        let mut now = start;
        // One try a frame at 60 frames a second.
        while r.again(now) {
            frames += 1;
            now += Duration::from_micros(16_667);
            assert!(frames < 10_000, "never gives up");
        }
        assert!(r.waited(now) >= INSTALL_PATIENCE);
        assert!(r.waited(now) < INSTALL_PATIENCE + Duration::from_millis(20));
        assert!(frames >= INSTALL_ATTEMPTS);
    }

    /// `name` inside a fresh temporary folder, deleted with the guard even when the
    /// test fails.
    fn temp(name: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        (tmp, dir)
    }

    fn request(session: u64) -> Request {
        Request::new(Vec::new(), session, crate::local_packs::vanilla_stack())
    }

    /// Waits for the next answer (at most a few seconds).
    fn answer(r: &mut Reloader) -> (Request, Result<Reloaded, String>) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(a) = r.poll(1024) {
                return a;
            }
            assert!(Instant::now() < until, "no answer");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn err(a: (Request, Result<Reloaded, String>)) -> (u64, String) {
        (a.0.session, a.1.expect_err("a failure"))
    }

    /// A build that runs until it is cancelled, stage by stage.
    fn endless() -> Build {
        Arc::new(|_: &Path, _: &Request, _, _, cancel: &Arc<AtomicBool>| {
            while !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err("cancelled".into())
        })
    }

    /// A transfer in play keeps the packs: the reloads of the session left, under way and
    /// waiting, are the next session's (the end of the one left gives up none of them),
    /// and come back to it.
    #[test]
    fn reloads_go_on_with_the_packs_a_transfer_keeps() {
        let mut r = Reloader::with_build(endless(), Duration::ZERO, Duration::from_secs(60));
        r.request(request(4), 1024);
        r.request(request(4), 1024);
        assert!(r.running.is_some() && r.next.is_some());
        r.move_session(4, 5);
        r.cancel_session(4, 1024);
        assert!(r.running.is_some() && r.next.is_some());
        r.cancel_session(5, 1024);
        assert_eq!(err(answer(&mut r)), (5, SESSION_OVER.into()));
        assert_eq!(err(answer(&mut r)), (5, SESSION_OVER.into()));
    }

    /// A session's reload under way is given up when the session is over: it comes back
    /// at once, failed, and its thread is told to stop; the next starts.
    #[test]
    fn a_reload_of_a_session_that_is_over_is_dropped() {
        let flag = Arc::new(AtomicBool::new(false));
        let seen = flag.clone();
        let build: Build = Arc::new(
            move |_: &Path, _: &Request, _, _, cancel: &Arc<AtomicBool>| {
                while !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                seen.store(true, Ordering::Relaxed);
                Err("cancelled".into())
            },
        );
        let mut r = Reloader::with_build(build, Duration::ZERO, Duration::from_secs(60));
        r.request(request(7), 1024);
        assert!(r.busy());
        r.cancel_session(7, 1024);
        assert_eq!(err(answer(&mut r)), (7, "its session is over".into()));
        assert!(!r.busy());
        let until = Instant::now() + Duration::from_secs(5);
        while !flag.load(Ordering::Relaxed) {
            assert!(Instant::now() < until, "the build was not told to stop");
            std::thread::sleep(Duration::from_millis(1));
        }
        // Another session's isn't touched.
        r.request(request(8), 1024);
        r.cancel_session(7, 1024);
        assert!(r.busy());
        r.cancel_session(8, 1024);
        assert_eq!(err(answer(&mut r)).0, 8);
    }

    /// A reload given up still runs until its next stage: no other starts until it has
    /// stopped (not even the client's own way back to vanilla's), so given-up builds
    /// can't pile up; then the waiting one starts.
    #[test]
    fn one_reload_thread_at_a_time() {
        use std::sync::atomic::AtomicUsize;
        let starts = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let (s, rel) = (starts.clone(), release.clone());
        let build: Build = Arc::new(
            move |_: &Path, _: &Request, _, _, cancel: &Arc<AtomicBool>| {
                s.fetch_add(1, Ordering::SeqCst);
                // A stage that takes its time to see the flag.
                while !(cancel.load(Ordering::Relaxed) && rel.load(Ordering::Relaxed)) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err("stopped".into())
            },
        );
        let mut r = Reloader::with_build(build, Duration::ZERO, Duration::from_secs(60));
        r.request(request(7), 1024);
        // (A busy machine can take its time to start a thread.)
        let until = Instant::now() + Duration::from_secs(30);
        while starts.load(Ordering::SeqCst) < 1 {
            assert!(Instant::now() < until, "the first reload never started");
            std::thread::sleep(Duration::from_millis(1));
        }
        r.cancel_session(7, 1024);
        assert_eq!(err(answer(&mut r)).0, 7);
        r.request(request(0), 1024);
        for _ in 0..50 {
            assert!(r.poll(1024).is_none());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(starts.load(Ordering::SeqCst), 1, "a second thread started");
        release.store(true, Ordering::Relaxed);
        let until = Instant::now() + Duration::from_secs(5);
        while starts.load(Ordering::SeqCst) < 2 {
            assert!(Instant::now() < until, "the waiting reload never started");
            r.poll(1024);
            std::thread::sleep(Duration::from_millis(1));
        }
        // The same past a deadline.
        let mut r = Reloader::with_build(
            endless_until(release.clone()),
            Duration::ZERO,
            Duration::from_millis(20),
        );
        release.store(false, Ordering::Relaxed);
        r.request(request(3), 1024);
        assert_eq!(err(answer(&mut r)), (3, "it took too long".into()));
        r.request(request(0), 1024);
        for _ in 0..30 {
            assert!(r.poll(1024).is_none());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            r.running.is_none(),
            "a second thread started past the deadline"
        );
        release.store(true, Ordering::Relaxed);
    }

    /// Runs until cancelled and let go.
    fn endless_until(release: Arc<AtomicBool>) -> Build {
        Arc::new(
            move |_: &Path, _: &Request, _, _, cancel: &Arc<AtomicBool>| {
                while !(cancel.load(Ordering::Relaxed) && release.load(Ordering::Relaxed)) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err("stopped".into())
            },
        )
    }

    /// A reload still building at its deadline is given up.
    #[test]
    fn a_reload_past_its_deadline_is_given_up() {
        let mut r = Reloader::with_build(endless(), Duration::ZERO, Duration::from_millis(30));
        r.request(request(3), 1024);
        assert_eq!(err(answer(&mut r)), (3, "it took too long".into()));
        assert!(!r.busy());
    }

    /// Reloads a server asks for start at least the interval apart, only the newest of
    /// those asked for meanwhile; the client's own don't wait.
    #[test]
    fn reloads_a_server_asks_for_are_spaced_and_coalesced() {
        let quick: Build =
            Arc::new(|_: &Path, _: &Request, _, _, _: &Arc<AtomicBool>| Err("built".into()));
        let mut r = Reloader::with_build(
            quick.clone(),
            Duration::from_millis(300),
            Duration::from_secs(60),
        );
        let started = Instant::now();
        r.request(request(1), 1024);
        assert_eq!(err(answer(&mut r)), (1, "built".into()));
        r.request(request(1), 1024);
        r.request(request(1), 1024);
        // The first of the two is overtaken; the second waits for the interval.
        assert_eq!(
            err(answer(&mut r)),
            (1, "overtaken by a newer reload".into())
        );
        assert_eq!(err(answer(&mut r)), (1, "built".into()));
        assert!(started.elapsed() >= Duration::from_millis(300));
        // Within the interval the client's own starts at once and a server's waits (judged
        // by what is running, not by the clock, which a busy machine can't keep to).
        let mut r = Reloader::with_build(quick, Duration::from_secs(60), Duration::from_secs(60));
        r.request(request(1), 1024);
        assert_eq!(err(answer(&mut r)), (1, "built".into()));
        r.request(request(0), 1024);
        assert!(r.running.is_some(), "the client's own reload waited");
        assert_eq!(err(answer(&mut r)), (0, "built".into()));
        r.request(request(1), 1024);
        assert!(
            r.running.is_none() && r.next.is_some(),
            "a server's reload did not wait"
        );
    }

    /// The client's own reload (F3+T, other packs) while a session's is under way or waits
    /// is made with the session's packs and answers it; the session never hears that its
    /// own was overtaken, and the packs in use before don't come back over it.
    #[test]
    fn the_clients_own_reload_takes_a_sessions_place() {
        let theirs = || {
            let mut r = request(6);
            r.packs = vec![(9, PathBuf::from("/server.zip"))];
            r
        };
        let ours = || {
            let mut r = request(0);
            r.packs = vec![(1, PathBuf::from("/before.zip"))];
            r.language = "ja_jp".into();
            r.force = true;
            r
        };
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        // Session 6's own runs until told to stop; what takes its place ends at once.
        let build: Build = Arc::new(
            move |_: &Path, r: &Request, _, _, cancel: &Arc<AtomicBool>| {
                log.lock().unwrap().push(r.clone());
                while r.language != "ja_jp" && !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err("built".into())
            },
        );
        let taken = Request {
            session: 6,
            packs: theirs().packs,
            ..ours()
        };
        let mut r = Reloader::with_build(
            build.clone(),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        r.request(theirs(), 1024);
        assert!(r.running.is_some());
        r.request(ours(), 1024);
        let (request, result) = answer(&mut r);
        assert_eq!(request, taken);
        assert_eq!(result.err().as_deref(), Some("built"));
        assert!(!r.busy() && r.poll(1024).is_none(), "one answer");
        assert_eq!(seen.lock().unwrap().last(), Some(&taken));
        // One that waits for the interval, too: and it doesn't wait on.
        let mut r = Reloader::with_build(build, Duration::from_secs(60), Duration::from_secs(60));
        r.last_server_start = Some(Instant::now());
        r.request(theirs(), 1024);
        assert!(r.running.is_none() && r.next.is_some());
        r.request(ours(), 1024);
        assert_eq!(answer(&mut r).0, taken);
        assert!(r.poll(1024).is_none(), "one answer");
        // Asked for twice, it still answers once.
        r.last_server_start = Some(Instant::now());
        r.request(theirs(), 1024);
        r.request(ours(), 1024);
        r.request(ours(), 1024);
        assert_eq!(answer(&mut r).0, taken);
        assert!(r.poll(1024).is_none(), "one answer");
    }

    /// Cancelled between stages, a real build stops (here before opening the packs).
    #[test]
    fn a_cancelled_build_stops() {
        let cancel = Arc::new(AtomicBool::new(true));
        let packs = [(1u128, PathBuf::from("/nowhere/p.zip"))];
        assert_eq!(
            build(Path::new("/nowhere"), &packs, 1024, true, &cancel).err(),
            Some("cancelled".to_owned())
        );
    }

    /// The server packs carry the reload's flag: once it is set, a stack of them is
    /// cancelled, and their builders stop inside their loops.
    #[test]
    fn server_packs_carry_the_reloads_flag() {
        let (_tmp, dir) = temp("flag");
        let p = dir.join("p.zip");
        std::fs::write(
            &p,
            zip_bytes(&[
                ("pack.mcmeta", MCMETA),
                ("assets/minecraft/lang/en_us.json", br#"{"a":"b"}"#),
            ]),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let opened = open_server_packs(&[(1, p)], &cancel).unwrap();
        let r = Resources::new(opened);
        assert!(!r.cancelled());
        assert_eq!(crate::language::load(&r, "en_us", 1).lang.len(), 1);
        cancel.store(true, Ordering::Relaxed);
        assert!(r.cancelled());
        assert!(crate::language::load(&r, "en_us", 1).lang.is_empty());
    }

    const MCMETA: &[u8] = br#"{"pack":{"description":"test","min_format":97,"max_format":97}}"#;

    /// Server packs can't make an atlas larger than [`MAX_SERVER_ATLAS`]; vanilla's
    /// alone gets what the GPU takes.
    #[test]
    fn server_packs_cap_the_atlas() {
        assert_eq!(atlas_limit(32768, 0), 32768);
        assert_eq!(atlas_limit(32768, 1), MAX_SERVER_ATLAS);
        assert_eq!(atlas_limit(4096, 3), 4096);
    }

    /// The session's check reads only the metadata: a zip with a valid pack.mcmeta is
    /// loadable, one without it (or with a broken one) is not.
    #[test]
    fn the_check_reads_the_packs_metadata() {
        let (_tmp, dir) = temp("check");
        let good = dir.join("good.zip");
        std::fs::write(&good, zip_bytes(&[("pack.mcmeta", MCMETA)])).unwrap();
        let none = dir.join("none.zip");
        std::fs::write(
            &none,
            zip_bytes(&[("assets/minecraft/lang/en_us.json", b"{}")]),
        )
        .unwrap();
        let broken = dir.join("broken.zip");
        std::fs::write(&broken, zip_bytes(&[("pack.mcmeta", b"{\"pack\":")])).unwrap();
        assert!(is_loadable(&good));
        assert!(!is_loadable(&none));
        assert!(!is_loadable(&broken));
        assert!(!is_loadable(&dir.join("missing.zip")));
    }

    /// A server pack's language goes over vanilla's, the newest pack over older ones.
    #[test]
    fn server_languages_stack_over_vanillas() {
        let (_tmp, dir) = temp("lang");
        let pack = |n: &str, lang: &str| {
            let p = dir.join(n);
            std::fs::write(
                &p,
                zip_bytes(&[
                    ("pack.mcmeta", MCMETA),
                    ("assets/minecraft/lang/en_us.json", lang.as_bytes()),
                ]),
            )
            .unwrap();
            open_server_pack(&p).unwrap()
        };
        let low = pack("low.zip", r#"{"a":"low","b":"low"}"#);
        let high = pack("high.zip", r#"{"b":"high","c":7}"#);
        let r = Resources::new(vec![low, high]);
        let lang = crate::language::load(&r, "en_us", 2).lang;
        assert_eq!(lang.get("a").map(String::as_str), Some("low"));
        assert_eq!(lang.get("b").map(String::as_str), Some("high"));
        // (Numbers and booleans read as their text: `GsonHelper.convertToString`.)
        assert_eq!(lang.get("c").map(String::as_str), Some("7"));
    }

    /// The player's packs' language goes over vanilla's and under the server's, and what
    /// they add is not bounded as a server's is.
    #[test]
    fn the_players_language_is_under_the_servers() {
        let (_tmp, dir) = temp("local-lang");
        let local = dir.join("local");
        std::fs::create_dir_all(local.join("assets/minecraft/lang")).unwrap();
        std::fs::write(local.join("pack.mcmeta"), MCMETA).unwrap();
        let mut big = String::from("{");
        for i in 0..MAX_LANG_ENTRIES + 5 {
            big += &format!("\"k{i}\":\"v\",");
        }
        big += "\"a\":\"local\",\"b\":\"local\"}";
        std::fs::write(local.join("assets/minecraft/lang/en_us.json"), big).unwrap();
        let entry = crate::local_packs::StackEntry {
            id: "file/local".into(),
            title: "local".into(),
            path: Some(local),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let mut opened = open_local_packs(&[entry], &cancel).unwrap();
        let local = opened.pop().flatten().expect("opened");
        let server = dir.join("server.zip");
        std::fs::write(
            &server,
            zip_bytes(&[
                ("pack.mcmeta", MCMETA),
                ("assets/minecraft/lang/en_us.json", br#"{"b":"server"}"#),
            ]),
        )
        .unwrap();
        // (As the reload stacks them: vanilla's would be under, from the game files.)
        let r = crate::game_files::with_packs(
            Path::new("/nowhere"),
            vec![Some(local)],
            vec![open_server_pack(&server).unwrap()],
        )
        .unwrap();
        let lang = crate::language::load(&r, "en_us", 1).lang;
        assert_eq!(lang.get("a").map(String::as_str), Some("local"));
        assert_eq!(lang.get("b").map(String::as_str), Some("server"));
        assert_eq!(lang.len(), MAX_LANG_ENTRIES + 7);
    }

    /// Past the cap, a server pack's language is left out.
    #[test]
    fn a_huge_server_language_is_left_out() {
        let (_tmp, dir) = temp("huge");
        let mut big = String::from("{");
        let n = MAX_LANG_BYTES / 20 + 10;
        for i in 0..n {
            big += &format!("\"k{i:08}\":\"vvvvv\",");
        }
        big += "\"end\":\"x\"}";
        let p = dir.join("big.zip");
        std::fs::write(
            &p,
            zip_bytes(&[
                ("pack.mcmeta", MCMETA),
                ("assets/minecraft/lang/en_us.json", big.as_bytes()),
            ]),
        )
        .unwrap();
        let r = Resources::new(vec![open_server_pack(&p).unwrap()]);
        assert!(crate::language::load(&r, "en_us", 1).lang.is_empty());
    }

    /// Entries a server's packs add stop at the cap; those they change don't count.
    #[test]
    fn server_language_entries_are_capped() {
        let (_tmp, dir) = temp("entries");
        let mut s = String::from("{");
        for i in 0..MAX_LANG_ENTRIES + 5 {
            s += &format!("\"{i}\":\"v\",");
        }
        s += "\"last\":\"v\"}";
        let p = dir.join("many.zip");
        std::fs::write(
            &p,
            zip_bytes(&[
                ("pack.mcmeta", MCMETA),
                ("assets/minecraft/lang/en_us.json", s.as_bytes()),
            ]),
        )
        .unwrap();
        let r = Resources::new(vec![open_server_pack(&p).unwrap()]);
        assert_eq!(
            crate::language::load(&r, "en_us", 1).lang.len(),
            MAX_LANG_ENTRIES
        );
    }

    /// A solid picture of `width` by `height` in `argb`, as PNG bytes (made here, no
    /// game file in it).
    fn solid_png(width: u32, height: u32, argb: u32) -> Vec<u8> {
        ruthenium_assets::Image {
            width,
            height,
            pixels: vec![argb; (width * height) as usize],
        }
        .encode_png()
    }

    /// The top left texel of a picture as RGBA bytes.
    fn first_texel(rgba: &[u8]) -> [u8; 4] {
        rgba[..4].try_into().unwrap()
    }

    /// RGBA bytes of an ARGB colour.
    fn rgba(argb: u32) -> [u8; 4] {
        [
            (argb >> 16) as u8,
            (argb >> 8) as u8,
            argb as u8,
            (argb >> 24) as u8,
        ]
    }

    /// F3 + S writes each atlas's mip levels and sprite list under vanilla's names.
    /// Needs the imported game (`RUTHENIUM_GAME_DIR`).
    #[test]
    fn the_atlases_are_dumped_under_vanillas_names() {
        let Some(game) = std::env::var_os("RUTHENIUM_GAME_DIR").map(PathBuf::from) else {
            eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
            return;
        };
        if crate::game_files::vanilla(&game).is_err() {
            eprintln!("no imported game in {}; skipped", game.display());
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("screenshots/debug");
        let n = super::debug_dump_atlases(&game, &[], &[], &dir).unwrap();
        assert_eq!(n, ruthenium_assets::atlas::ATLASES.len());
        for name in [
            "minecraft_textures_atlas_blocks.png_0.png",
            "minecraft_textures_atlas_blocks.png_4.png",
            "minecraft_textures_atlas_blocks.png.txt",
            "minecraft_textures_atlas_gui.png_0.png",
            "minecraft_textures_atlas_celestials.png.txt",
        ] {
            assert!(dir.join(name).is_file(), "{name}");
        }
        assert!(!dir.join("minecraft_textures_atlas_gui.png_1.png").exists());
        let index =
            std::fs::read_to_string(dir.join("minecraft_textures_atlas_blocks.png.txt")).unwrap();
        assert!(
            index.contains("minecraft:block/stone"),
            "{}",
            &index[..200.min(index.len())]
        );
    }

    /// Every consumer of the world's pictures and of the sounds reads the reload's stack:
    /// a server pack's file wins over vanilla's for the particles, a mob, armour (the
    /// game's own and a pack's in its own namespace), the default skins, the overlays
    /// (vignette, underwater), the sky, the colour maps, the shadow, the glint, the
    /// cracks, the paintings, the HUD's sprites and effect icons, and the sound events
    /// (`Minecraft.reloadResourcePacks` hands every reload listener the same stack).
    /// Needs the imported game (`RUTHENIUM_GAME_DIR`) and its exports.
    #[test]
    fn a_server_packs_files_win_over_vanillas_everywhere() {
        let Some(game) = std::env::var_os("RUTHENIUM_GAME_DIR").map(PathBuf::from) else {
            eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
            return;
        };
        if crate::game_files::vanilla(&game).is_err() {
            eprintln!("no imported game in {}; skipped", game.display());
            return;
        }
        // Each file its own colour, none of them vanilla's.
        let pictures: &[(&str, u32, u32, u32)] = &[
            ("minecraft:textures/particle/flame.png", 8, 8, 0xFF10_2030),
            (
                "minecraft:textures/entity/zombie/zombie.png",
                64,
                64,
                0xFF11_2131,
            ),
            (
                "minecraft:textures/entity/equipment/humanoid/diamond.png",
                64,
                32,
                0xFF12_2232,
            ),
            (
                "custom:textures/entity/equipment/humanoid/ruby.png",
                64,
                32,
                0xFF13_2333,
            ),
            (
                "custom:textures/entity/banner/flag.png",
                64,
                64,
                0xFF20_3040,
            ),
            (
                "minecraft:textures/entity/player/wide/steve.png",
                64,
                64,
                0xFF14_2434,
            ),
            (
                "minecraft:textures/misc/vignette.png",
                256,
                256,
                0xFF15_2535,
            ),
            (
                "minecraft:textures/misc/underwater.png",
                64,
                64,
                0xFF16_2636,
            ),
            (
                "minecraft:textures/environment/celestial/sun.png",
                32,
                32,
                0xFF17_2737,
            ),
            (
                "minecraft:textures/colormap/grass.png",
                256,
                256,
                0xFF18_2838,
            ),
            ("minecraft:textures/misc/shadow.png", 16, 16, 0xFF19_2939),
            (
                "minecraft:textures/misc/enchanted_glint_item.png",
                64,
                64,
                0xFF1A_2A3A,
            ),
            (
                "minecraft:textures/block/destroy_stage_0.png",
                16,
                16,
                0xFF1B_2B3B,
            ),
            ("minecraft:textures/painting/kebab.png", 16, 16, 0xFF1C_2C3C),
            (
                "minecraft:textures/gui/sprites/hud/heart/full.png",
                9,
                9,
                0xFF1D_2D3D,
            ),
            (
                "minecraft:textures/mob_effect/speed.png",
                18,
                18,
                0xFF1E_2E3E,
            ),
            (
                "minecraft:textures/entity/equipment/horse_body/diamond.png",
                64,
                64,
                0xFF1F_2F3F,
            ),
        ];
        let mut files: Vec<(String, Vec<u8>)> = vec![("pack.mcmeta".into(), MCMETA.to_vec())];
        for (id, w, h, c) in pictures {
            let (ns, path) = id.split_once(':').unwrap();
            files.push((format!("assets/{ns}/{path}"), solid_png(*w, *h, *c)));
        }
        files.push((
            "assets/custom/equipment/ruby.json".into(),
            br#"{"layers":{"humanoid":[{"texture":"custom:ruby"}]}}"#.to_vec(),
        ));
        // Sounds: a new event in the pack's own namespace, and one of vanilla's replaced.
        files.push((
            "assets/custom/sounds.json".into(),
            br#"{"test.beep":{"sounds":["custom:beep"]}}"#.to_vec(),
        ));
        files.push((
            "assets/minecraft/sounds.json".into(),
            br#"{"ui.button.click":{"replace":true,"sounds":["custom:beep"]}}"#.to_vec(),
        ));
        files.push((
            "assets/custom/sounds/beep.ogg".into(),
            b"not decoded here".to_vec(),
        ));
        let named: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let (_tmp, dir) = temp("everywhere");
        let path = dir.join("pack.zip");
        std::fs::write(&path, zip_bytes(&named)).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let r = match build(&game, &[(1, path)], 16384, true, &cancel) {
            Ok(r) => r,
            Err(e) if e.contains("prepare") => {
                eprintln!("the game's exports are missing ({e}); skipped");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        let colour = |id: &str| pictures.iter().find(|p| p.0 == id).unwrap().3;
        let world = r.world.expect("the world's assets");
        // The particle atlas.
        let p = world.particles.as_ref().expect("particles");
        let flame = p.atlas.sprite(&Id::minecraft("flame").unwrap()).unwrap();
        assert_eq!(
            p.atlas.levels[0].get(flame.x + flame.padding, flame.y + flame.padding),
            colour("minecraft:textures/particle/flame.png"),
            "particle"
        );
        // Entities and what they wear.
        let b = world.block_entities.as_ref().expect("block entities");
        let picture = |list: &[(String, ruthenium_render::SkyImage)], key: &str| {
            let (_, i) = list
                .iter()
                .find(|(k, _)| k == key)
                .unwrap_or_else(|| panic!("no {key}"));
            first_texel(&i.rgba)
        };
        // Read on first sight, from the packs the reload hands the renderer.
        let resources = b.resources.as_ref().expect("the packs");
        let lazy = |key: &str| {
            let i = ruthenium_render::block_entity::renderer::entity_picture(resources, key, 16384)
                .unwrap_or_else(|| panic!("no {key}"));
            first_texel(&i.rgba)
        };
        assert_eq!(
            lazy("zombie/zombie"),
            rgba(colour("minecraft:textures/entity/zombie/zombie.png"))
        );
        assert_eq!(
            lazy("equipment/horse_body/diamond"),
            rgba(colour(
                "minecraft:textures/entity/equipment/horse_body/diamond.png"
            ))
        );
        assert_eq!(
            lazy("equipment/humanoid/diamond"),
            rgba(colour(
                "minecraft:textures/entity/equipment/humanoid/diamond.png"
            ))
        );
        assert_eq!(
            lazy("custom:equipment/humanoid/ruby"),
            rgba(colour("custom:textures/entity/equipment/humanoid/ruby.png"))
        );
        assert_eq!(
            b.equipment.get("custom:ruby").unwrap().humanoid[0].texture,
            "custom:ruby"
        );
        assert!(
            b.equipment.get("minecraft:diamond").is_some(),
            "vanilla's stay"
        );
        assert_eq!(
            lazy("custom:banner/flag"),
            rgba(colour("custom:textures/entity/banner/flag.png"))
        );
        assert_eq!(
            picture(&b.textures, "player/wide/steve"),
            rgba(colour("minecraft:textures/entity/player/wide/steve.png"))
        );
        let one = |i: &Option<ruthenium_render::SkyImage>| first_texel(&i.as_ref().unwrap().rgba);
        assert_eq!(
            one(&b.shadow),
            rgba(colour("minecraft:textures/misc/shadow.png"))
        );
        assert_eq!(
            one(&b.glint[1]),
            rgba(colour("minecraft:textures/misc/enchanted_glint_item.png"))
        );
        let paintings = ruthenium_render::block_entity::renderer::painting_atlas(resources, 16384)
            .expect("paintings");
        let kebab = paintings.sprites["minecraft:kebab"];
        let at = |a: &ruthenium_render::SkyImage, uv: [f32; 4]| {
            let (x, y) = (
                (uv[0] * a.width as f32) as usize,
                (uv[1] * a.height as f32) as usize,
            );
            let i = (y * a.width as usize + x) * 4;
            first_texel(&a.rgba[i..])
        };
        assert_eq!(
            at(&paintings.atlas, kebab),
            rgba(colour("minecraft:textures/painting/kebab.png"))
        );
        // Overlays, sky, colour maps, cracks.
        assert_eq!(
            one(&world.vignette),
            rgba(colour("minecraft:textures/misc/vignette.png"))
        );
        assert_eq!(
            one(&world.underwater),
            rgba(colour("minecraft:textures/misc/underwater.png"))
        );
        assert_eq!(
            one(&world.sky.sun),
            rgba(colour("minecraft:textures/environment/celestial/sun.png"))
        );
        assert_eq!(
            world.colour_maps.grass[0],
            colour("minecraft:textures/colormap/grass.png")
        );
        assert_eq!(
            first_texel(&world.cracks[0].rgba),
            rgba(colour("minecraft:textures/block/destroy_stage_0.png"))
        );
        // The HUD's sprites and the effects' icons.
        let gui = world.gui.as_ref().expect("the GUI atlas");
        for (sprite, file) in [
            (
                "hud/heart/full",
                "minecraft:textures/gui/sprites/hud/heart/full.png",
            ),
            (
                "mob_effect/speed",
                "minecraft:textures/mob_effect/speed.png",
            ),
        ] {
            let s = gui.sprite(&Id::minecraft(sprite).unwrap()).unwrap();
            assert_eq!(
                gui.levels[0].get(s.x + s.padding, s.y + s.padding),
                colour(file),
                "{sprite}"
            );
        }
        // Sounds: the pack's event is there, and vanilla's click plays the pack's file.
        let (events, _) = r.sounds.events();
        assert!(events.get("custom:test.beep").is_some());
        let click = events.get("minecraft:ui.button.click").unwrap();
        let files: Vec<String> = click
            .sounds
            .iter()
            .map(|s| s.file_id().to_string())
            .collect();
        assert_eq!(files, ["custom:sounds/beep.ogg"]);
    }

    /// A finished reload's answer still queued when its session ends is dropped by
    /// `cancel_session`, so it can never be applied afterwards; other sessions' stay.
    #[test]
    fn cancel_session_purges_queued_completed_answer() {
        let build: Build =
            Arc::new(|_: &Path, _: &Request, _, _, _| Err("simulated result".into()));
        let mut r = Reloader::with_build(build, Duration::ZERO, Duration::from_secs(60));
        r.answers.push_back((request(9), Err("finished".into())));
        r.answers.push_back((request(5), Err("other".into())));
        r.cancel_session(9, 1024);
        let mut left = Vec::new();
        while let Some(a) = r.poll(1024) {
            left.push(err(a));
        }
        assert_eq!(left, [(5, "other".to_owned())]);
    }
}
