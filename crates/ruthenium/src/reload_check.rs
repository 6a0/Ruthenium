//! `--exercise-reloads`: a world's first load and resource reloads that fail on the way,
//! made from vanilla's own assets, on the real renderer. The run fails if a texture
//! outlives the load or reload it was made for, if clouds missing from one picture don't
//! come with the next one that has them, if the items' vertices a reload retired are
//! never taken back, if items asked for when there is no room left for their vertices
//! never get any though those before them are gone, or if a reload that finds the upload
//! ring full puts anything in place, isn't put in place once there is room, or waits
//! without end.
//!
//! The failures are made by spoiling what was built: a block atlas or a particle atlas
//! too large for any GPU (`TextureTable::create` refuses it as a real failure would).
//! The full ring is a reload's own, right after another one, or one filled on purpose
//! with one-texel textures until it takes no more images for the frame.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use ruthenium_gpu::TextureDesc;
use ruthenium_render::{Renderer, WorldAssets};

use crate::resource_reload::InstallRetry;

/// Items asked for at once: enough to take a share of the items' vertex page.
const ITEMS: Range<u32> = 0..256;
/// The bytes the items' vertices are held to so that they run out, the items that use them
/// up, those asked for after them, and the frames each of the two are given.
const ITEM_BUDGET: u64 = 2 << 20;
const CROWDING: Range<u32> = 0..1000;
const LATECOMERS: Range<u32> = 1000..1200;
const CROWDED: u32 = 2 * SETTLE;
const MADE_ROOM: u32 = 6 * SETTLE;
/// Frames between two steps: for the uploads of a load to be on their way, the items'
/// vertices to be copied, or retired ones to be taken back.
const SETTLE: u32 = 60;
/// Meshing threads of the world the check loads (it meshes nothing).
const WORKERS: usize = 1;
/// Frames the upload ring is kept full under a waiting reload before it is let go.
const HELD_FULL: u32 = 10;
/// How long the reload kept waiting for good waits, and its tries at the least.
const GIVE_UP_AFTER: Duration = Duration::from_millis(250);
const GIVE_UP_TRIES: u32 = 5;
/// One-texel textures made at most to fill the upload ring for a frame.
const MAX_FILLERS: usize = 4096;
/// A filler texture's side: 256 KiB a texture, so the ring fills in tens of them.
const FILLER: u32 = 256;

/// A reload whose world assets the renderer refused for now, tried again each frame.
struct Waiting {
    assets: Box<WorldAssets>,
    retry: InstallRetry,
    /// Frames the ring is still kept full before each try; `None`: for good, until the
    /// reload gives up, as it has to.
    held: Option<u32>,
    what: &'static str,
}

/// The data folder `--exercise-reloads` runs on when it is given none: a new, empty one
/// of its own, removed when this goes, so the check never writes the user's files (it
/// reads only the game files, from the per-user folder: [`game_dir`]).
pub struct CheckData(PathBuf);

impl CheckData {
    pub fn new() -> std::io::Result<CheckData> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "ruthenium-reload-check-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&path)?;
        Ok(CheckData(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CheckData {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("[reload-check] could not remove {}: {e}", self.0.display());
        }
    }
}

/// The game files the check builds its assets from: the given data folder's, else the
/// per-user one's (read only).
pub fn game_dir(given: Option<&Path>, per_user: Option<&Path>) -> Option<PathBuf> {
    given.or(per_user).map(|d| d.join("game"))
}

pub struct ReloadCheck {
    game: PathBuf,
    frame: u32,
    failures: Vec<String>,
    done: bool,
    /// Textures alive after a reload that worked.
    live: u32,
    waiting: Option<Waiting>,
}

impl ReloadCheck {
    pub fn new(game: PathBuf) -> ReloadCheck {
        ReloadCheck {
            game,
            frame: 0,
            failures: Vec::new(),
            done: false,
            live: 0,
            waiting: None,
        }
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn failures(&self) -> &[String] {
        &self.failures
    }

    /// Vanilla's world assets, built anew.
    fn assets(&self, renderer: &Renderer) -> Result<WorldAssets, String> {
        let max = renderer.gpu().caps().max_image_dimension_2d;
        let cancel = Arc::new(AtomicBool::new(false));
        crate::resource_reload::build(&self.game, &[], max, true, &cancel)?
            .world
            .ok_or_else(|| "no world assets".to_owned())
    }

    fn fail(&mut self, what: String) {
        eprintln!("[reload-check] FAILED: {what}");
        self.failures.push(what);
    }

    /// Once a frame, before the frame is drawn: a step every [`SETTLE`] frames, so that
    /// each load or reload finds the upload ring as a reload in play does.
    pub fn step(&mut self, renderer: &mut Renderer) {
        if self.done {
            return;
        }
        let (step, settling) = (self.frame / SETTLE, !self.frame.is_multiple_of(SETTLE));
        let result = match step {
            11.. if self.waiting.is_none() => {
                self.items_short_of_room(renderer, self.frame - 11 * SETTLE)
            }
            _ if settling => {
                self.try_again(renderer);
                // The items' steps: their vertices are made and staged as in play.
                if step >= 5 {
                    renderer.exercise_items(ITEMS);
                }
                Ok(())
            }
            0 => self.failed_first_load(renderer),
            1 => self.cloudless_load(renderer),
            2 => self.clouds_come(renderer),
            3 => self.failed_reload(renderer),
            4 => self.recovering_reload(renderer),
            5 => {
                renderer.exercise_items(ITEMS);
                Ok(())
            }
            6 => self.retire_items(renderer),
            7 => {
                self.items_taken_back(renderer);
                Ok(())
            }
            _ if self.waiting.is_some() => Err(format!(
                "{} still waits after {SETTLE} frames",
                self.waiting.as_ref().map_or("", |w| w.what)
            )),
            8 => self.back_to_back(renderer),
            9 => self.held_full(renderer),
            _ => self.full_for_good(renderer),
        };
        if let Err(e) = result {
            self.fail(e);
            self.done = true;
        }
        self.frame += 1;
        if self.done {
            eprintln!(
                "[reload-check] {}",
                if self.failures.is_empty() {
                    "passed".to_owned()
                } else {
                    format!("{} failure(s)", self.failures.len())
                }
            );
        }
    }

    /// A first load whose terrain can't be made leaves no texture behind.
    fn failed_first_load(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        if renderer.has_world() {
            return Err("a world is loaded already".to_owned());
        }
        let before = renderer.texture_stats().live;
        let mut broken = self.assets(renderer)?;
        broken.atlas_width = u32::MAX;
        if renderer.load_world(broken, WORKERS).is_ok() {
            return Err("a block atlas too large for the GPU loaded".to_owned());
        }
        let after = renderer.texture_stats().live;
        if after != before {
            self.fail(format!(
                "a first load that failed left {} texture(s) behind",
                i64::from(after) - i64::from(before)
            ));
        }
        Ok(())
    }

    /// The next first load, without a picture of clouds: none.
    fn cloudless_load(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let mut cloudless = self.assets(renderer)?;
        cloudless.clouds = None;
        renderer
            .load_world(cloudless, WORKERS)
            .map_err(|e| format!("the world didn't load: {e}"))?;
        if renderer.has_clouds() {
            return Err("clouds without a picture of them".to_owned());
        }
        Ok(())
    }

    /// Clouds missing until now come with a reload that has a picture of them.
    fn clouds_come(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        renderer
            .replace_world(self.assets(renderer)?, WORKERS)
            .map_err(|e| format!("the reload failed: {e}"))?;
        if !renderer.has_clouds() {
            self.fail("a reload with a picture of clouds brought no clouds".to_owned());
        }
        self.live = renderer.texture_stats().live;
        Ok(())
    }

    /// A reload that fails on the particles' atlas...
    fn failed_reload(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let mut broken = self.assets(renderer)?;
        let Some(p) = &mut broken.particles else {
            return Err("vanilla's assets have no particles".to_owned());
        };
        p.atlas.width = u32::MAX;
        if renderer.replace_world(broken, WORKERS).is_ok() {
            return Err("a particle atlas too large for the GPU loaded".to_owned());
        }
        Ok(())
    }

    /// ... and the one that recovers from it leave as many textures as one reload does.
    fn recovering_reload(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        renderer
            .replace_world(self.assets(renderer)?, WORKERS)
            .map_err(|e| format!("the recovering reload failed: {e}"))?;
        let after = renderer.texture_stats().live;
        if after != self.live {
            self.fail(format!(
                "a reload that failed, and the one after it, left {} texture(s) behind",
                i64::from(after) - i64::from(self.live)
            ));
        }
        Ok(())
    }

    /// Reloads once the items' vertices are there: they are retired.
    fn retire_items(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let held = renderer.item_pool_stats().ok_or("no block entities")?;
        if held.live == 0 {
            return Err("no item's vertices were made".to_owned());
        }
        renderer
            .replace_world(self.assets(renderer)?, WORKERS)
            .map_err(|e| format!("the reload failed: {e}"))?;
        let retired = renderer.item_pool_stats().ok_or("no block entities")?;
        eprintln!(
            "[reload-check] {} items' vertices ({} bytes) retired by a reload",
            held.live, retired.retiring_bytes
        );
        if retired.retiring == 0 {
            return Err("the reload retired no item's vertices".to_owned());
        }
        Ok(())
    }

    /// Fills the upload ring's bytes for this frame: textures of [`FILLER`] texels square,
    /// staged as behind a loading screen (where a world's burst is staged, and where only
    /// bytes, not a batch's count of images, can refuse it), until the ring (or the
    /// texture table) takes no more. They are destroyed again with [`Self::unfill`] once
    /// the reload has tried.
    fn fill(renderer: &mut Renderer) -> Result<Vec<ruthenium_gpu::TextureId>, String> {
        let texels = vec![0; (FILLER * FILLER * 4) as usize];
        let fillers = renderer
            .exercise_fill_uploads(TextureDesc::rgba8(FILLER, FILLER), &texels, MAX_FILLERS)
            .map_err(|e| format!("a filler texture failed: {e}"))?;
        if fillers.len() == MAX_FILLERS {
            Self::unfill(renderer, fillers);
            return Err(format!(
                "{MAX_FILLERS} filler textures didn't fill the ring"
            ));
        }
        Ok(fillers)
    }

    fn unfill(renderer: &mut Renderer, fillers: Vec<ruthenium_gpu::TextureId>) {
        for id in fillers {
            renderer.destroy_texture(id);
        }
    }

    /// Tries a reload's world assets: on a full ring, they must come back with nothing
    /// of them in place (the textures alive, the world and its clouds as they were).
    /// Returns them if they have to wait.
    fn install(
        &mut self,
        renderer: &mut Renderer,
        assets: WorldAssets,
        what: &str,
    ) -> Result<Option<Box<WorldAssets>>, String> {
        let before = renderer.texture_stats().live;
        let ring = renderer.upload_stats().ring_occupied;
        match renderer.install_world(assets, WORKERS) {
            Ok(()) => Ok(None),
            Err(r) => match r.assets {
                Some(assets) => {
                    let after = renderer.texture_stats().live;
                    if after != before {
                        self.fail(format!(
                            "{what}, refused on a full ring, left {} texture(s) behind",
                            i64::from(after) - i64::from(before)
                        ));
                    }
                    let taken = renderer.upload_stats().ring_occupied;
                    if taken != ring {
                        self.fail(format!(
                            "{what}, refused on a full ring, kept {} bytes of it staged",
                            i128::from(taken) - i128::from(ring)
                        ));
                    }
                    if !renderer.has_world() || !renderer.has_clouds() {
                        self.fail(format!("{what}, refused on a full ring, took the world's"));
                    }
                    Ok(Some(assets))
                }
                None => Err(format!("{what} failed: {}", r.error)),
            },
        }
    }

    /// A reload put in place leaves as many textures as one reload does.
    fn installed(&mut self, renderer: &Renderer, what: &str) {
        let after = renderer.texture_stats().live;
        if after != self.live {
            self.fail(format!(
                "{what} left {} texture(s) behind once in place",
                i64::from(after) - i64::from(self.live)
            ));
        }
    }

    /// Once a frame while a reload waits: the ring kept full as asked, and the reload
    /// tried again, until it is in place or gives up.
    fn try_again(&mut self, renderer: &mut Renderer) {
        let Some(mut w) = self.waiting.take() else {
            return;
        };
        let full = match w.held {
            Some(0) => false,
            Some(n) => {
                w.held = Some(n - 1);
                true
            }
            None => true,
        };
        let fillers = if full {
            match Self::fill(renderer) {
                Ok(f) => f,
                Err(e) => return self.fail(e),
            }
        } else {
            Vec::new()
        };
        let tried = self.install(renderer, *w.assets, w.what);
        Self::unfill(renderer, fillers);
        match tried {
            Ok(None) if w.held.is_none() => {
                self.fail(format!("{} was put in place on a ring kept full", w.what));
            }
            Ok(None) => {
                eprintln!(
                    "[reload-check] {} in place after {} refusal(s)",
                    w.what,
                    w.retry.refused()
                );
                self.installed(renderer, w.what);
            }
            Ok(Some(assets)) => {
                let now = Instant::now();
                if w.retry.again(now) {
                    w.assets = assets;
                    self.waiting = Some(w);
                } else if w.held.is_some() {
                    self.fail(format!(
                        "{} gave up after {} refusal(s) with room in the ring",
                        w.what,
                        w.retry.refused()
                    ));
                } else {
                    eprintln!(
                        "[reload-check] {} gave up after {} refusal(s) in {:.2} s",
                        w.what,
                        w.retry.refused(),
                        w.retry.waited(now).as_secs_f64()
                    );
                }
            }
            Err(e) => self.fail(e),
        }
    }

    /// A reload right after another one, in the same frame: vanilla's two bursts fit the
    /// ring together (a burst is held to bytes, not to a frame batch's count of images),
    /// so the second is in place at once and the first one's textures go.
    fn back_to_back(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let (first, second) = (self.assets(renderer)?, self.assets(renderer)?);
        renderer
            .replace_world(first, WORKERS)
            .map_err(|e| format!("the first of two reloads failed: {e}"))?;
        let what = "the second of two reloads in a frame";
        match self.install(renderer, second, what)? {
            None => {
                self.installed(renderer, what);
                Ok(())
            }
            Some(_) => Err(format!(
                "{what} was refused: two of vanilla's bursts no longer fit the ring together"
            )),
        }
    }

    /// A reload on a ring kept full for a few frames waits that long, and is in place
    /// once the ring has room.
    fn held_full(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let assets = Box::new(self.assets(renderer)?);
        self.waiting = Some(Waiting {
            assets,
            retry: InstallRetry::new(Instant::now()),
            held: Some(HELD_FULL),
            what: "a reload on a ring kept full",
        });
        self.try_again(renderer);
        Ok(())
    }

    /// A reload on a ring that stays full gives up after its time, leaving nothing.
    fn full_for_good(&mut self, renderer: &mut Renderer) -> Result<(), String> {
        let assets = Box::new(self.assets(renderer)?);
        self.waiting = Some(Waiting {
            assets,
            retry: InstallRetry::with_patience(Instant::now(), GIVE_UP_AFTER, GIVE_UP_TRIES),
            held: None,
            what: "a reload on a ring full for good",
        });
        self.try_again(renderer);
        Ok(())
    }

    /// Items that use up the room for vertices, then others once those are gone from sight:
    /// room is made for them. The last step; `frame` counts from its first.
    fn items_short_of_room(&mut self, renderer: &mut Renderer, frame: u32) -> Result<(), String> {
        if frame == 0 {
            renderer.exercise_item_budget(ITEM_BUDGET);
        }
        if frame < CROWDED {
            let (items, ready) = renderer.exercise_items(CROWDING);
            if frame + 1 == CROWDED && ready == items {
                return Err(format!("{items} items fit {ITEM_BUDGET} bytes"));
            }
            return Ok(());
        }
        let (items, ready) = renderer.exercise_items(LATECOMERS);
        if ready == items {
            let after = frame - CROWDED;
            eprintln!("[reload-check] {items} items without room had it after {after} frames");
            self.done = true;
        } else if frame >= CROWDED + MADE_ROOM {
            return Err(format!(
                "{} of {items} items never had room, {MADE_ROOM} frames after the others went",
                items - ready
            ));
        }
        Ok(())
    }

    /// Frames later, every retired range is free again.
    fn items_taken_back(&mut self, renderer: &Renderer) {
        let Some(s) = renderer.item_pool_stats() else {
            return self.fail("no block entities".to_owned());
        };
        eprintln!(
            "[reload-check] item vertex pool: {} live, {} retiring ({} bytes), {} free bytes, {} failed",
            s.live, s.retiring, s.retiring_bytes, s.free_bytes, s.failures
        );
        if s.retiring > 0 {
            self.fail(format!(
                "{} bytes of items' vertices retired by a reload were never taken back",
                s.retiring_bytes
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_s_own_data_folder_goes_with_it() {
        let data = CheckData::new().unwrap();
        let path = data.path().to_owned();
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        std::fs::create_dir_all(path.join("config")).unwrap();
        std::fs::write(path.join("config/client.toml"), "").unwrap();
        let other = CheckData::new().unwrap();
        assert_ne!(other.path(), path);
        drop(data);
        assert!(!path.exists());
    }

    #[test]
    fn the_game_files_come_from_the_given_folder_else_the_user_s() {
        let (given, user) = (Path::new("/given"), Path::new("/user"));
        assert_eq!(game_dir(Some(given), Some(user)), Some(given.join("game")));
        assert_eq!(game_dir(None, Some(user)), Some(user.join("game")));
        assert_eq!(game_dir(None, None), None);
    }
}
