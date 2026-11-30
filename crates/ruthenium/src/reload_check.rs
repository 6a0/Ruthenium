//! `--exercise-reloads`: a world's first load and resource reloads that fail on the way,
//! made from vanilla's own assets, on the real renderer. The run fails if a texture
//! outlives the load or reload it was made for, if clouds missing from one picture don't
//! come with the next one that has them, or if the items' vertices a reload retired are
//! never taken back.
//!
//! The failures are made by spoiling what was built: a block atlas or a particle atlas
//! too large for any GPU (`TextureTable::create` refuses it as a real failure would).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ruthenium_render::{Renderer, WorldAssets};

/// Items asked for at once: enough to take a share of the items' vertex page.
const ITEMS: u32 = 256;
/// Frames between two steps: for the uploads of a load to be on their way, the items'
/// vertices to be copied, or retired ones to be taken back.
const SETTLE: u32 = 60;
/// Meshing threads of the world the check loads (it meshes nothing).
const WORKERS: usize = 1;

pub struct ReloadCheck {
    game: PathBuf,
    frame: u32,
    failures: Vec<String>,
    done: bool,
    /// Textures alive after a reload that worked.
    live: u32,
}

impl ReloadCheck {
    pub fn new(game: PathBuf) -> ReloadCheck {
        ReloadCheck {
            game,
            frame: 0,
            failures: Vec::new(),
            done: false,
            live: 0,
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
            _ if settling => {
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
            _ => {
                self.items_taken_back(renderer);
                self.done = true;
                Ok(())
            }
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
