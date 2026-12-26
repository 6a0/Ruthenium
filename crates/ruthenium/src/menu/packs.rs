//! The server's resource packs in the menus: the prompt (vanilla's `PackConfirmScreen`,
//! as Ruthenium's own form), the server list entry's setting as the answer leaves it,
//! the download toast, and the reloads the session asks for, made by a [`Reloader`] and
//! handed to the renderer, the sound and the language once built.
//!
//! The prompt's words are the menus' own (vanilla's English, never a server pack's: a
//! pack could otherwise turn Yes into No); the server's text under them is shown as
//! plain text, at most [`MAX_PROMPT_CHARS`] characters in at most
//! [`MAX_PROMPT_LINES`] lines, wrapped and scrolled, with nothing in it that can be
//! clicked.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use ruthenium_net::server_list::PackStatus;
use ruthenium_protocol::nbt::Tag;
use ruthenium_render::Renderer;
use ruthenium_sim::session::{DownloadProgress, PackPrompt, PackToast, ResourceReload};
use ruthenium_ui::hud::toast::SystemToastId;
use ruthenium_ui::modern::Action;

use super::{FormKind, Menu, Screen, button};
use crate::local_packs::{LocalStack, Repository, is_vanilla, same_stack, stack_of};
use crate::resource_reload::{InstallRetry, Reloaded, Reloader, Request, in_order};

/// Characters of the server's own prompt shown (the rest is cut): a server's text
/// component can be as long as a packet, and the form lays out every line.
pub const MAX_PROMPT_CHARS: usize = 2000;
/// Lines of it shown.
pub const MAX_PROMPT_LINES: usize = 40;
/// Message lines the prompt shows at once; the wheel scrolls the rest.
const PROMPT_WINDOW: usize = 9;

/// The menus' part of the server's packs.
#[derive(Debug, Default)]
pub(super) struct PackState {
    pub reloader: Option<Reloader>,
    /// Reloads asked for, started once the renderer is at hand.
    pub wanted: Vec<Request>,
    /// The first world's (vanilla) assets were asked for.
    pub world_requested: bool,
    /// The session's number (the reloads' answers go to the session that asked).
    pub session_number: u64,
    /// The prompt shows: whether it is over the world, and whether it is required.
    pub prompt: Option<(bool, bool)>,
    /// The packs the sound and the language were last given (none: vanilla's).
    pub given: Vec<(u128, PathBuf)>,
    /// Development: every server's setting is this (`--server-packs`).
    pub status_override: Option<PackStatus>,
    /// The packs the sound engine's files are of (none: vanilla's).
    pub sounds_of: Vec<(u128, PathBuf)>,
    /// A session whose packs are what the renderer has ended: no world is drawn until
    /// vanilla's assets are back.
    pub stale: bool,
    /// The largest texture the GPU takes, once known.
    pub max_texture: Option<u32>,
    /// Orders the sound engine's file swaps, so a late one can't undo a newer one.
    pub sound_swaps: SoundSwaps,
    /// The session (its number) in which a build of vanilla's own resources last
    /// failed: not tried again until the next session starts (see `reload_failed`).
    pub vanilla_failed: Option<u64>,
    /// Reloads built and not yet put in place, oldest first: the first one's world
    /// assets wait for room in the upload ring (see [`InstallRetry`]).
    pub reload_installs: VecDeque<Built>,
    /// The server packs in use (`given`), lowest first, as the Resource Packs readout
    /// names them.
    pub readout_names: Vec<String>,
    /// The player's packs folder (none: no packs of the player's, for this run).
    pub folder: Option<PathBuf>,
    /// The packs listed and those chosen (`Minecraft.resourcePackRepository`), once read.
    pub repository: Option<Repository>,
    /// The player's packs the resources are to be made of now, lowest first.
    pub local: LocalStack,
    /// The player's packs of the resources in use (`given`'s), and of the sound's files.
    pub given_local: LocalStack,
    pub sounds_local: LocalStack,
    /// The player's packs in use, lowest first, as the Resource Packs readout names them
    /// (`None`: the game's own).
    pub readout_local: Vec<Option<String>>,
    /// What each server pack in use says of itself and how compatible it is, lowest
    /// first (the packs screen lists them).
    pub server_listing: Vec<(
        serde_json::Value,
        ruthenium_assets::pack_meta::Compatibility,
    )>,
    /// The Resource Packs' lists, while the Options window's Resources section shows.
    pub view: Option<Box<super::packs_screen::PacksView>>,
    /// The left button went down on them (its release goes to them too).
    pub pressed: bool,
    /// Its icons, to be let go next frame.
    pub icons_to_free: Vec<ruthenium_gpu::TextureId>,
}

/// A reload as built, waiting its turn to be put in place.
#[derive(Debug)]
pub(super) struct Built {
    request: Request,
    result: Result<Reloaded, String>,
    /// Since when its world assets have been refused, if they have.
    retry: Option<InstallRetry>,
}

/// The client's own reload `request` takes the place of the one of the session under way
/// (`session`) that is built and not yet put in place, if there is one
/// ([`Request::take_over`]); one of a session that is over is left to be dropped.
fn take_waiting(request: &mut Request, session: Option<u64>, installs: &mut VecDeque<Built>) {
    if let Some(i) = installs
        .iter()
        .rposition(|b| b.request.session != 0 && Some(b.request.session) == session)
        && let Some(built) = installs.remove(i)
    {
        request.take_over(built.request);
    }
}

/// What became of a reload's resources.
enum Applied {
    /// In place (true), or the renderer couldn't take them (false).
    Done(bool),
    /// The renderer has no room for its world assets now: tried again next frame.
    Waiting(Box<Reloaded>, InstallRetry),
}

/// Swaps of the sound engine's files, numbered: the swap back to vanilla's at a
/// session's end is made on a thread, and a reload's own swap (the next server's sounds)
/// may come first; the late one is then dropped instead of putting vanilla's over it.
#[derive(Debug, Clone, Default)]
pub struct SoundSwaps(std::sync::Arc<std::sync::Mutex<u64>>);

impl SoundSwaps {
    fn lock(&self) -> std::sync::MutexGuard<'_, u64> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A swap to be made later (on a thread): its number.
    pub fn begin(&self) -> u64 {
        let mut n = self.lock();
        *n += 1;
        *n
    }

    /// Makes swap `n` with `swap`, unless a newer one has begun or been made since.
    pub fn finish(&self, n: u64, swap: impl FnOnce()) -> bool {
        let current = self.lock();
        if *current != n {
            return false;
        }
        swap();
        true
    }

    /// Makes a swap now; any begun before it is dropped.
    pub fn now(&self, swap: impl FnOnce()) {
        let mut n = self.lock();
        *n += 1;
        swap();
    }
}

/// The server's prompt as plain text, cut to size: control characters (but line breaks)
/// as spaces, format characters stripped, consecutive combining marks capped to prevent
/// vertical Zalgo overflow, at most [`MAX_PROMPT_CHARS`] characters and
/// [`MAX_PROMPT_LINES`] lines.
pub fn prompt_lines(text: &str) -> Vec<String> {
    let mut combining_run = 0usize;
    let cleaned: String = text
        .chars()
        .filter(|&c| {
            if is_format_char(c) {
                return false;
            }
            if is_combining_mark(c) {
                combining_run += 1;
                return combining_run <= 2;
            }
            combining_run = 0;
            true
        })
        .take(MAX_PROMPT_CHARS)
        .map(|c| if c != '\n' && c.is_control() { ' ' } else { c })
        .collect();
    cleaned
        .split('\n')
        .map(|l| l.trim_end().to_owned())
        .take(MAX_PROMPT_LINES)
        .collect()
}

/// Non-spacing / enclosing combining marks (common Unicode blocks used in Zalgo text).
fn is_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// Unicode's format characters (general category Cf): bidirectional overrides and
/// isolates, which can make the server's text read in another order than it is
/// (`Yes` shown where `No` is meant), zero-width ones that hide what is there, the byte
/// order mark, interlinear annotation marks and tags. They are left out of the prompt.
pub fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{600}'..='\u{605}'
            | '\u{61C}'
            | '\u{6DD}'
            | '\u{70F}'
            | '\u{890}'..='\u{891}'
            | '\u{8E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// The toast's two lines (`download.pack.*` in vanilla's English).
pub fn toast_lines(t: &PackToast) -> Option<(String, Option<String>)> {
    match *t {
        PackToast::Progress {
            count,
            total,
            progress,
        } => Some((
            format!("Downloading resource pack {count}/{total}"),
            progress.map(|p| match p {
                DownloadProgress::Percent(p) => format!("Progress: {p}%"),
                DownloadProgress::Bytes(b) => {
                    format!("Progress: {} (total size unknown)", human_bytes(b))
                }
            }),
        )),
        PackToast::Failed { failed, total } => Some((
            format!("{failed} out of {total} pack(s) failed to download"),
            None,
        )),
        PackToast::Hide => None,
    }
}

/// `Unit.humanReadable`.
pub fn human_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let exp = ((bytes as f64).ln() / 1024f64.ln()) as i32;
    let pre = "KMGTPE".as_bytes()[(exp - 1).clamp(0, 5) as usize] as char;
    format!("{:.1} {pre}B", bytes as f64 / 1024f64.powi(exp))
}

impl Menu {
    /// Development: joins with this Server Resource Packs setting whatever the server
    /// list says (`--server-packs`).
    pub fn set_server_packs(&mut self, status: PackStatus) {
        self.packs.status_override = Some(status);
    }

    /// The session asks about its packs (`addOrUpdatePackPrompt`): the prompt shows, or
    /// the one showing takes the newest push's words.
    pub(super) fn pack_prompt_arrived(&mut self, p: PackPrompt) {
        let in_world = match self.packs.prompt {
            Some((in_world, _)) => in_world,
            // (Joining, or a level loading: that goes on after the answer.)
            None => {
                !self.dialog_while_joining()
                    && !matches!(
                        self.screen,
                        Screen::Form(
                            FormKind::Connecting | FormKind::CodeOfConduct | FormKind::Playing,
                            ..
                        ) | Screen::Respawning
                    )
            }
        };
        if in_world {
            self.game.release(self.session.as_ref());
        }
        let server = p.prompt.as_ref().map(|t| self.prompt_text(t));
        let (title, line1, line2) = if p.required {
            (
                "Required Resource Pack",
                "This server requires the use of a custom resource pack.",
                "Rejecting this custom resource pack will disconnect you from this server.",
            )
        } else {
            (
                "Server Resource Pack",
                "This server recommends the use of a custom resource pack.",
                "Would you like to download and install it automagically?",
            )
        };
        let mut lines = vec![line1.to_owned(), line2.to_owned()];
        if let Some(server) = server {
            lines.push(String::new());
            lines.push("Message from server:".into());
            lines.extend(server);
        }
        let buttons = if p.required {
            vec![
                button("Proceed", Action::Confirm),
                button("Disconnect", Action::Cancel),
            ]
        } else {
            vec![button("Yes", Action::Confirm), button("No", Action::Cancel)]
        };
        if let Screen::Form(FormKind::PackPrompt, form, _) = &mut self.screen {
            form.update_prompt(title.to_owned(), lines, buttons, PROMPT_WINDOW, &self.fonts);
        } else {
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            self.session_form(FormKind::PackPrompt, title, &refs, buttons);
            if let Screen::Form(FormKind::PackPrompt, form, _) = &mut self.screen {
                form.set_message_window(PROMPT_WINDOW, &self.fonts);
            }
        }
        self.packs.prompt = Some((in_world, p.required));
    }

    /// The server's text component as the prompt shows it: in vanilla's language only.
    fn prompt_text(&mut self, t: &Tag) -> Vec<String> {
        let lang = self.joiner.as_mut().map(|j| j.data());
        let empty = std::collections::HashMap::new();
        let lang = lang.as_ref().map_or(&empty, |d| &d.lang);
        prompt_lines(&crate::join::plain_text(t, lang))
    }

    /// The prompt's Yes (Proceed) or No (Disconnect); Escape is No, as vanilla's
    /// `ConfirmScreen` has it.
    pub(super) fn answer_pack_prompt(&mut self, accept: bool) {
        let Some((in_world, _)) = self.packs.prompt.take() else {
            self.screen = Screen::Servers;
            return;
        };
        let Some(s) = &self.session else {
            self.screen = Screen::Servers;
            return;
        };
        s.answer_pack_prompt(accept);
        // (Declining a required pack: the session closes, with vanilla's reason.)
        if self.death.is_some() {
            self.death_form();
        } else if in_world {
            self.enter_game();
        } else {
            self.connecting_form(ruthenium_net::connection::Stage::Joining);
        }
    }

    /// The level is in while the prompt shows: the world comes after the answer.
    pub(super) fn pack_prompt_over_world(&mut self) {
        if let Some((in_world, _)) = &mut self.packs.prompt {
            *in_world = true;
        }
    }

    /// The prompt was put away without an answer (another screen took its place): the
    /// session forgets its packs, as vanilla does.
    pub(super) fn check_pack_prompt(&mut self) {
        if self.packs.prompt.is_some()
            && !matches!(self.screen, Screen::Form(FormKind::PackPrompt, ..))
        {
            self.packs.prompt = None;
            if let Some(s) = &self.session {
                s.dismiss_pack_prompt();
            }
        }
    }

    /// The server list's setting for the server joined, as the answer left it
    /// (`ServerList.saveSingleServer`).
    pub(super) fn pack_status_changed(&mut self, status: PackStatus) {
        let (name, ip) = (self.server_name.clone(), self.server_address.clone());
        if let Some(s) = &mut self.servers {
            if let Some(e) = crate::servers::entry_named(&mut s.list, &name, &ip) {
                e.pack_status = status;
                s.save();
            }
        } else if let Some(p) = &self.servers_path {
            let mut list = ruthenium_net::server_list::ServerList::load(p);
            if let Some(e) = crate::servers::entry_named(&mut list, &name, &ip) {
                e.pack_status = status;
                if let Err(e) = list.save(p) {
                    eprintln!("[ruthenium] couldn't save {}: {e}", p.display());
                }
            }
        }
    }

    /// The server list's setting for the server about to be joined (`Prompt` for one
    /// that isn't in the list).
    pub(super) fn entry_pack_status(&self, name: &str, ip: &str) -> PackStatus {
        if let Some(s) = self.packs.status_override {
            return s;
        }
        let mut list = match (&self.servers, &self.servers_path) {
            (Some(s), _) => s.list.clone(),
            (None, Some(p)) => ruthenium_net::server_list::ServerList::load(p),
            (None, None) => return PackStatus::Prompt,
        };
        crate::servers::entry_named(&mut list, name, ip)
            .map_or(PackStatus::Prompt, |e| e.pack_status)
    }

    /// The session is over (it closed, or another took its place): its reloads are
    /// given up, and its server's packs go (`clearDownloadedResourcePacks`). The
    /// language and the sounds are vanilla's again at once; the world's assets come back
    /// with a reload, and until then no world is drawn, so the next server's never shows
    /// with this one's pictures, font or models.
    pub(super) fn packs_session_over(&mut self) {
        let number = self.packs.session_number;
        self.packs.wanted.retain(|r| r.session != number);
        // (One built that still waits for room, too: the session left stays a moment to
        // close, and would have it put in place.)
        self.packs
            .reload_installs
            .retain(|b| b.request.session != number);
        self.packs.prompt = None;
        self.system_toast_hide(SystemToastId::PackDownload);
        let max = self.packs.max_texture.unwrap_or(16384);
        if let Some(reloader) = &mut self.packs.reloader {
            reloader.cancel_session(number, max);
        }
        if let Some(j) = &mut self.joiner {
            // (Without a server's packs, the language and sounds are the player's packs'
            // and stay.)
            if !self.packs.given.is_empty() {
                j.set_server_language(None);
            }
            if !self.packs.sounds_of.is_empty() {
                self.packs.sounds_of.clear();
                // Vanilla's for now: the player's packs' come back with the reload.
                self.packs.sounds_local = crate::local_packs::vanilla_stack();
                let (sound, game) = (j.sound().clone(), j.game());
                let swaps = self.packs.sound_swaps.clone();
                let n = swaps.begin();
                let spawned = std::thread::Builder::new()
                    .name("vanilla-sounds".into())
                    .spawn(move || {
                        let Some(game) = game else { return };
                        match crate::game_files::vanilla(&game) {
                            Ok(r) => {
                                let files = ruthenium_audio::SoundFiles::new(r);
                                if !swaps.finish(n, || sound.replace_files(files)) {
                                    eprintln!(
                                        "[sound] vanilla's sounds came after newer ones: dropped"
                                    );
                                }
                            }
                            Err(e) => eprintln!("[sound] no vanilla sounds: {e}"),
                        }
                    });
                if let Err(e) = spawned {
                    eprintln!("[sound] no thread for vanilla's sounds: {e}");
                }
            }
        }
        // Once only: leaving ends a session here and again when its Closed event comes,
        // and a second request would overtake the first and build vanilla's again.
        let vanilla_pending = self
            .packs
            .wanted
            .iter()
            .any(|r| r.session == 0 && r.packs.is_empty())
            || self
                .packs
                .reloader
                .as_ref()
                .is_some_and(Reloader::vanilla_pending);
        if (!self.packs.given.is_empty() || self.packs.stale) && !vanilla_pending {
            self.packs.stale = true;
            self.packs
                .wanted
                .push(Request::new(Vec::new(), 0, self.packs.local.clone()));
        }
    }

    /// A transfer in play kept the server's packs (`Minecraft.disconnect(screen, true)`):
    /// they go on into the session that now has the number `session_number`, which was
    /// `from`'s. Its reloads, asked for, under way, ended and not yet answered or waiting
    /// to be put in place, are the next session's to hear of; the resources, the language
    /// and the sounds in use stay.
    pub(super) fn packs_carried_over(&mut self, from: u64) {
        let to = self.packs.session_number;
        let waiting = self.packs.reload_installs.iter_mut();
        for r in self
            .packs
            .wanted
            .iter_mut()
            .chain(waiting.map(|b| &mut b.request))
        {
            if r.session == from {
                r.session = to;
            }
        }
        if let Some(reloader) = &mut self.packs.reloader {
            reloader.move_session(from, to);
        }
    }

    /// The session asks for its resources again.
    pub(super) fn reload_asked(&mut self, r: ResourceReload) {
        self.packs.wanted.push(Request::new(
            r.packs,
            self.packs.session_number,
            self.packs.local.clone(),
        ));
    }

    /// Starts the reloads asked for, and hands what a finished one built to the
    /// renderer, the sound and the language; the session that asked hears how it went.
    pub(super) fn sync_reloads(&mut self, renderer: &mut Renderer) {
        let max = renderer.gpu().caps().max_image_dimension_2d;
        self.packs.max_texture = Some(max);
        if self.packs.reloader.is_none() {
            let game = self.joiner.as_ref().and_then(|j| j.game());
            self.packs.reloader = Some(Reloader::new(game, true));
        }
        self.local_packs_start();
        let wanted = std::mem::take(&mut self.packs.wanted);
        let Some(reloader) = &mut self.packs.reloader else {
            return;
        };
        for mut r in wanted {
            // The client's own, with a session's built and waiting for room: that one is
            // let go of, or this would put the packs in use before it back over it.
            if r.session == 0 {
                let session = self.session.as_ref().map(|_| self.packs.session_number);
                take_waiting(&mut r, session, &mut self.packs.reload_installs);
            }
            // The resources in use are already of these packs (vanilla makes them again;
            // here they stay, and the world isn't meshed again for nothing). Never take
            // this fast path while assets are stale or sounds differ.
            if !self.packs.stale
                && !r.force
                && !reloader.busy()
                && self.packs.reload_installs.is_empty()
                && (renderer.has_world() || self.session.is_none())
                && r.packs == self.packs.given
                && self.packs.sounds_of == self.packs.given
                && same_stack(&r.local, &self.packs.given_local)
                && same_stack(&self.packs.sounds_local, &self.packs.given_local)
            {
                eprintln!("[ruthenium] the resources in use are of these packs already");
                if r.session == self.packs.session_number
                    && let Some(s) = &self.session
                {
                    s.resources_reloaded(true);
                }
                continue;
            }
            r.language = self.settings.settings.language.clone();
            reloader.request(r, max);
        }
        // The first world's assets (or recovering from a failed vanilla cleanup reload):
        // vanilla's, unless a reload is already building them, or one failed in this
        // session (tried again only once the next session starts).
        let busy = reloader.busy() || !self.packs.reload_installs.is_empty();
        let want = self.vanilla_wanted(self.session.is_some(), renderer.has_world(), busy);
        let Some(reloader) = &mut self.packs.reloader else {
            return;
        };
        if want {
            self.packs.world_requested = true;
            if !reloader.busy() {
                let mut r = Request::new(Vec::new(), 0, self.packs.local.clone());
                r.language = self.settings.settings.language.clone();
                reloader.request(r, max);
            }
        }
        while let Some((request, result)) = reloader.poll(max) {
            self.packs.reload_installs.push_back(Built {
                request,
                result,
                retry: None,
            });
        }
        let mut installs = std::mem::take(&mut self.packs.reload_installs);
        in_order(&mut installs, |built| self.reload_install(built, renderer));
        installs.append(&mut self.packs.reload_installs);
        self.packs.reload_installs = installs;
    }

    /// Puts a built reload in place and tells the session that asked how it went, or
    /// hands it back when its world assets have to wait for room.
    fn reload_install(&mut self, built: Built, renderer: &mut Renderer) -> Option<Built> {
        let Built {
            request,
            result,
            retry,
        } = built;
        let active = request.session == 0
            || (self.session.is_some() && request.session == self.packs.session_number);
        if !active {
            eprintln!(
                "[ruthenium] dropping reload from ended session {}",
                request.session
            );
            return None;
        }
        let (ok, superseded) = match result {
            Ok(r) => match self.apply_reload(r, &request, retry, renderer) {
                Applied::Done(ok) => (ok, false),
                Applied::Waiting(r, retry) => {
                    return Some(Built {
                        request,
                        result: Ok(*r),
                        retry: Some(retry),
                    });
                }
            },
            Err(e) => {
                eprintln!("[ruthenium] the resource reload failed: {e}");
                (false, crate::resource_reload::superseded(&e))
            }
        };
        if !ok && !superseded && !is_vanilla(&request.local) {
            // The player's packs go (`clearResourcePacksOnError`); a session that asked
            // hears of it and recovers with vanilla's under its packs, the client's own
            // reload is made again with vanilla's.
            self.local_packs_failed(request.session == 0);
            if request.session == 0 {
                return None;
            }
        }
        if !ok && request.session == 0 {
            // The first world's assets didn't build: ask again with the next session.
            self.packs.world_requested = false;
            if !superseded {
                self.vanilla_reload_failed();
            }
        }
        // (Overtaken is no failure to tell the session of: the newer one answers.)
        if request.session == self.packs.session_number
            && request.session != 0
            && !superseded
            && let Some(s) = &self.session
        {
            s.resources_reloaded(ok);
        }
        None
    }

    /// Whether this frame asks for vanilla's own resources: in a session, the first
    /// world's (none drawn yet, none asked for) or the way back from a session's packs
    /// (`stale`, nothing building), unless they failed to build in this session.
    fn vanilla_wanted(&self, in_session: bool, has_world: bool, busy: bool) -> bool {
        in_session
            && self.packs.vanilla_failed != Some(self.packs.session_number)
            && ((!has_world && !self.packs.world_requested) || (self.packs.stale && !busy))
    }

    /// Puts a reload's resources in use: false if the renderer couldn't take them (then
    /// `stale` is set so a clean vanilla restoration reload is never skipped). World
    /// assets the renderer has no room for now wait, nothing of them in place, and are
    /// tried again next frame, for as long as `retry` (since when they have waited)
    /// allows; then the reload fails as above.
    fn apply_reload(
        &mut self,
        mut r: Reloaded,
        request: &Request,
        retry: Option<InstallRetry>,
        renderer: &mut Renderer,
    ) -> Applied {
        if let Some(world) = r.world.take() {
            let had = renderer.has_world();
            if let Err(refused) = renderer.install_world(world, self.mesh_workers) {
                let e = refused.error;
                if let Some(assets) = refused.assets {
                    let now = Instant::now();
                    let mut retry = retry.unwrap_or_else(|| {
                        eprintln!("[ruthenium] the world's new assets wait for room: {e}");
                        eprintln!(
                            "[ruthenium] the table's textures by what made them: {}",
                            renderer.texture_census()
                        );
                        InstallRetry::new(now)
                    });
                    if retry.again(now) {
                        r.world = Some(*assets);
                        return Applied::Waiting(Box::new(r), retry);
                    }
                    eprintln!(
                        "[ruthenium] gave up on the world's new assets after {} tries in {:.1} s",
                        retry.refused(),
                        retry.waited(now).as_secs_f64()
                    );
                }
                eprintln!("[ruthenium] the world's new assets didn't load: {e}");
                // Nothing of them is in place, but mark stale anyway, so a clean vanilla
                // reload runs on recovery or leave and the fast path never skips it.
                if had {
                    self.packs.stale = true;
                }
                return Applied::Done(false);
            }
            // Return startup/reload temporary heap arenas (JSON ASTs, PNG staging, rayon
            // worker scratch) back to the OS now that WorldAssets has been installed.
            ruthenium_assets::map::trim_heap();
        }
        if let Some(j) = &mut self.joiner {
            j.set_server_language(
                (r.packs > 0 || r.local)
                    .then(|| (r.language.clone(), r.resources.clone(), r.packs)),
            );
            j.set_skin_resources(r.resources.clone());
            if self.packs.sounds_of != request.packs
                || !same_stack(&self.packs.sounds_local, &request.local)
            {
                let sound = j.sound();
                self.packs.sound_swaps.now(|| sound.replace_files(r.sounds));
                self.packs.sounds_of = request.packs.clone();
                self.packs.sounds_local = request.local.clone();
            }
        }
        self.packs.stale = false;
        self.packs.given = request.packs.clone();
        self.packs.given_local = request.local.clone();
        self.packs.readout_local = request
            .local
            .iter()
            .map(|e| e.path.as_ref().map(|_| e.title.clone()))
            .collect();
        self.packs.server_listing = r
            .descriptions
            .iter()
            .cloned()
            .zip(r.compatibility.iter().copied())
            .collect();
        self.packs.readout_names = r
            .descriptions
            .iter()
            .map(|d| super::readouts::pack_name(d, &*r.lang))
            .collect();
        let local: Vec<&str> = request
            .local
            .iter()
            .filter(|e| e.path.is_some())
            .map(|e| e.id.as_str())
            .collect();
        eprintln!(
            "[ruthenium] resources in use: vanilla's{}{}",
            if local.is_empty() {
                String::new()
            } else {
                format!(" with {}", local.join(", "))
            },
            if r.packs > 0 {
                format!(" with {} server pack(s)", r.packs)
            } else {
                String::new()
            }
        );
        Applied::Done(true)
    }

    /// Development and tests: the player's packs folder (none: no packs of the
    /// player's this run, `--local-packs off`).
    pub fn set_pack_folder(&mut self, folder: Option<PathBuf>) {
        self.packs.folder = folder;
    }

    /// Every pack vanilla lists now: its own, the built-ins, the server's in use, the
    /// folder's (none of the latter two without a folder).
    pub(super) fn discover_packs(&self) -> Vec<crate::local_packs::PackInfo> {
        let Some(folder) = &self.packs.folder else {
            return vec![crate::local_packs::PackInfo::vanilla()];
        };
        let game = self.joiner.as_ref().and_then(|j| j.game());
        let servers = self
            .packs
            .given
            .iter()
            .enumerate()
            .map(|(i, (id, _))| {
                let (d, c) = self.packs.server_listing.get(i).cloned().unwrap_or((
                    serde_json::Value::String(String::new()),
                    ruthenium_assets::pack_meta::Compatibility::Compatible,
                ));
                crate::local_packs::server_pack(i, *id, d, c)
            })
            .collect();
        crate::local_packs::discover(folder, game.as_deref(), servers)
    }

    /// The packs listed and chosen at start-up (`Options.loadSelectedResourcePacks`): the
    /// resources are made with them if there are any but vanilla's. Not before the first-run
    /// setup is over: without the game files there are no built-in packs to be found, and a
    /// reload fails, so packs the settings hold would be deselected as gone or broken.
    pub(super) fn local_packs_start(&mut self) {
        if self.packs.repository.is_some() || self.setup.is_some() {
            return;
        }
        let mut repository = Repository::new(self.discover_packs());
        if self.packs.folder.is_some() {
            self.settings
                .settings
                .resource_packs
                .load_into(&mut repository);
        }
        self.packs.local = stack_of(&repository);
        self.packs.repository = Some(repository);
        if !is_vanilla(&self.packs.local) {
            self.local_packs_changed(false);
        }
    }

    /// The player's packs chosen changed (the packs screen's Done), or are to be read
    /// again (`force`: F3+T, `Minecraft.reloadResourcePacks`): the resources are made
    /// again with them under the server's in use.
    pub(super) fn local_packs_changed(&mut self, force: bool) {
        if let Some(repository) = &self.packs.repository {
            self.packs.local = stack_of(repository);
        }
        let mut request = Request::new(self.packs.given.clone(), 0, self.packs.local.clone());
        request.force = force;
        // (One asked for meanwhile is overtaken by this one.)
        self.packs
            .wanted
            .retain(|r| !(r.session == 0 && r.packs == request.packs));
        self.packs.wanted.push(request);
    }

    /// F3+T (`Minecraft.reloadResourcePacks`): the packs listed again, those chosen that
    /// are still there kept, and the resources made again.
    pub fn reload_resource_packs(&mut self) {
        let available = self.discover_packs();
        match &mut self.packs.repository {
            Some(r) => r.reload(available),
            None => self.packs.repository = Some(Repository::new(available)),
        }
        self.local_packs_changed(true);
    }

    /// The debug key's F3 + T: the packs read again and the resources made again.
    pub fn reload_resource_packs_key(&mut self) {
        eprintln!("[ruthenium] reloading resource packs (F3 + T)");
        self.reload_resource_packs();
    }

    /// A reload with the player's packs failed (`clearResourcePacksOnError`,
    /// Minecraft.java:842-852): none of them is chosen any more (saved so), the
    /// `resourcePack.load_fail` toast shows, and the client's own reload (`again`) is
    /// made again without them.
    fn local_packs_failed(&mut self, again: bool) {
        eprintln!("[ruthenium] the reload with the player's packs failed: they are all deselected");
        self.settings.settings.resource_packs = crate::local_packs::Selection::default();
        self.settings.save();
        if let Some(r) = &mut self.packs.repository {
            r.set_selected(&[]);
        }
        self.packs.local = crate::local_packs::vanilla_stack();
        self.packs_load_failed_toast();
        if again {
            let mut request = Request::new(self.packs.given.clone(), 0, self.packs.local.clone());
            request.force = true;
            self.packs.wanted.push(request);
        }
    }

    /// Vanilla's own resources didn't build (a cleanup after a session, or the first
    /// world's). Vanilla retries nothing: a reload of the vanilla pack alone that fails
    /// crashes the game (`rollbackResourcePacks` with one pack selected, Minecraft.java:834),
    /// and a recovery reload that fails ends in `abortResourcePackRecovery`
    /// (Minecraft.java:853): it leaves the world for the title screen with the
    /// `resourcePack.load_fail` toast. Here that is what happens (without the crash): the
    /// session, which has nothing to be drawn with, is left for the title screen, the
    /// toast shows, and vanilla's resources are tried again only once another session
    /// starts, at most once per session, instead of every frame while they are missing.
    fn vanilla_reload_failed(&mut self) {
        self.packs.vanilla_failed = Some(self.packs.session_number);
        self.packs_load_failed_toast();
        if self.session.is_some() {
            eprintln!("[ruthenium] vanilla's resources didn't build: leaving the server");
            self.leave();
            self.screen = Screen::Title;
        }
        // (Leaving asks for vanilla's again: not until the next session.)
        self.packs
            .wanted
            .retain(|r| !(r.session == 0 && r.packs.is_empty()));
    }

    /// `addResourcePackLoadFailToast` (`resourcePack.load_fail`).
    fn packs_load_failed_toast(&mut self) {
        self.system_toast_update(
            SystemToastId::PackLoadFailure,
            "Resource reload failed",
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hostile prompt is cut to size, its control characters blanked.
    #[test]
    fn the_server_prompt_is_bounded() {
        let long = "x".repeat(MAX_PROMPT_CHARS * 3);
        let lines = prompt_lines(&long);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].chars().count(), MAX_PROMPT_CHARS);
        let many = "a\n".repeat(MAX_PROMPT_LINES * 5);
        assert_eq!(prompt_lines(&many).len(), MAX_PROMPT_LINES);
        assert_eq!(prompt_lines("a\u{7}b\u{1b}[2Jc\r\nd"), ["a b [2Jc", "d"]);
        // Format characters go: a right-to-left override, isolates, zero widths, the BOM.
        assert_eq!(
            prompt_lines("Click \u{202E}oN\u{202C} \u{2066}x\u{2069}\u{200B}y\u{FEFF}\u{E0041}"),
            ["Click oN xy"]
        );
        // They don't count against the cap.
        let hidden = format!("{}a", "\u{200B}".repeat(MAX_PROMPT_CHARS));
        assert_eq!(prompt_lines(&hidden), ["a"]);
    }

    /// A session that ends gives up its reloads, puts the language back to vanilla's at
    /// once, and keeps its packs' world from being drawn until vanilla's assets are back.
    #[test]
    fn the_end_of_a_session_goes_back_to_vanilla_at_once() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.set_joiner(crate::join::Joiner::new(None, None));
        let mut lang = std::collections::HashMap::new();
        lang.insert("death.attack.generic".to_owned(), "PACK %s".to_owned());
        if let Some(j) = &mut m.joiner {
            let loaded = crate::language::Loaded {
                code: "en_us".into(),
                languages: Default::default(),
                lang: std::sync::Arc::new(lang),
                rtl: false,
            };
            let resources = std::sync::Arc::new(ruthenium_assets::Resources::new(Vec::new()));
            j.set_server_language(Some((loaded, resources, 0)));
        }
        m.packs.session_number = 4;
        m.packs.given = vec![(1, PathBuf::from("/p.zip"))];
        m.packs.wanted.push(Request::new(
            vec![(1, PathBuf::from("/p.zip"))],
            4,
            crate::local_packs::vanilla_stack(),
        ));
        m.packs_session_over();
        // Leaving ends it here and again when its Closed event comes: one request.
        m.packs_session_over();
        let lang = m.joiner.as_mut().unwrap().server_lang();
        assert!(!lang.contains_key("death.attack.generic"));
        assert!(m.packs.stale);
        assert!(m.world_view().is_none());
        assert_eq!(
            m.packs.wanted,
            [Request::new(
                Vec::new(),
                0,
                crate::local_packs::vanilla_stack()
            )]
        );
        // Without packs in use there is nothing to go back from.
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.packs_session_over();
        assert!(!m.packs.stale && m.packs.wanted.is_empty());
    }

    /// A transfer in play keeps the packs in use: the language stays the packs', no
    /// vanilla reload is asked for, and what the session left asked for is the next
    /// one's. One in configuration goes back to vanilla's as any session's end does; so
    /// does a kept transfer whose session can't start.
    #[cfg(feature = "dev-offline")]
    #[test]
    fn a_transfer_in_play_keeps_the_packs_in_use() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        use ruthenium_sim::session::{KeptPacks, Transfer};
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.set_joiner(crate::join::Joiner::new(None, None));
        let pack_lang = |m: &mut Menu| {
            let mut lang = std::collections::HashMap::new();
            lang.insert("death.attack.generic".to_owned(), "PACK %s".to_owned());
            if let Some(j) = &mut m.joiner {
                let loaded = crate::language::Loaded {
                    code: "en_us".into(),
                    languages: Default::default(),
                    lang: std::sync::Arc::new(lang),
                    rtl: false,
                };
                let resources = std::sync::Arc::new(ruthenium_assets::Resources::new(Vec::new()));
                j.set_server_language(Some((loaded, resources, 0)));
            }
        };
        let has_pack_lang = |m: &mut Menu| {
            let lang = m.joiner.as_mut().unwrap().server_lang();
            lang.contains_key("death.attack.generic")
        };
        let to = |packs| Transfer {
            to: ruthenium_net::ServerAddress::new("127.0.0.1", 1),
            state: Default::default(),
            packs,
        };
        m.start_join("Lobby", "127.0.0.1:1");
        assert!(m.session.is_some());
        pack_lang(&mut m);
        let given = vec![(1, PathBuf::from("/p.zip"))];
        let number = m.packs.session_number;
        m.packs.given = given.clone();
        m.packs.wanted.push(Request::new(
            given.clone(),
            number,
            crate::local_packs::vanilla_stack(),
        ));
        m.start_transfer(to(KeptPacks::handed_for_tests()));
        assert!(m.session.is_some());
        assert_eq!(
            m.packs.wanted,
            [Request::new(
                given.clone(),
                number + 1,
                crate::local_packs::vanilla_stack()
            )]
        );
        assert!(!m.packs.stale);
        assert!(has_pack_lang(&mut m));
        // In configuration: dropped.
        m.start_transfer(to(KeptPacks::default()));
        assert!(m.packs.stale);
        assert!(!has_pack_lang(&mut m));
        assert_eq!(
            m.packs.wanted,
            [Request::new(
                Vec::new(),
                0,
                crate::local_packs::vanilla_stack()
            )]
        );
        // Kept, but the next session can't start: dropped too.
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.start_join("Lobby", "127.0.0.1:1");
        m.packs.given = given;
        m.start_transfer(to(KeptPacks::handed_for_tests()));
        assert!(m.session.is_none());
        assert!(m.packs.stale);
    }

    /// A reload built and waiting for room goes with its session, unless a transfer
    /// carries the packs on: then it is the next session's. The client's own stays.
    #[test]
    fn a_built_reload_waiting_for_room_follows_its_session() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        let waiting = |m: &Menu| -> Vec<u64> {
            let built = m.packs.reload_installs.iter();
            built.map(|b| b.request.session).collect()
        };
        for session in [0, 4] {
            m.packs.reload_installs.push_back(Built {
                request: Request::new(Vec::new(), session, crate::local_packs::vanilla_stack()),
                result: Err("not built in this test".into()),
                retry: None,
            });
        }
        m.packs.session_number = 5;
        m.packs_carried_over(4);
        assert_eq!(waiting(&m), [0, 5]);
        m.packs_session_over();
        assert_eq!(waiting(&m), [0]);
    }

    /// The notices are system toasts (`SystemToast`): the warning that the server's chat
    /// can't be verified stays ten seconds and takes two slots, so a toast after it
    /// stacks under it; the download's toast is updated in place and told to go; the
    /// server's notices go with the session, a failed reload's stays.
    #[test]
    fn the_notices_are_toasts_that_stack_and_go_with_the_session() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        use ruthenium_ui::hud::toast::SystemText;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        assert!(m.toast_titles().is_empty());
        m.system_toast(
            SystemToastId::UnsecureServerWarning,
            "Chat messages can't be verified",
            Some("Messages sent on this server may be modified and might not reflect the original message"),
        );
        m.system_toast_update(
            SystemToastId::PackDownload,
            "Downloading resource pack 1/1",
            None,
        );
        m.system_toast_update(
            SystemToastId::PackDownload,
            "Downloading resource pack 1/1",
            Some("Progress: 50%"),
        );
        assert_eq!(
            m.toast_titles(),
            [
                "Chat messages can't be verified",
                "Downloading resource pack 1/1"
            ]
        );
        // Placed as they are drawn at a GUI scale of 2: the warning in slots 0 and 1, the
        // download under it.
        let fonts = ruthenium_ui::text::Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let slots =
            |t: &SystemText| ruthenium_ui::modern::toast::system_toast_slots(&fonts, t, 2.0);
        let toasts = &mut m.advancements.toasts;
        toasts.update_measured(0, 1.0, &slots);
        toasts.update_measured(0, 1.0, &slots);
        toasts.update_measured(600, 1.0, &slots);
        let placed: Vec<(usize, f32)> = toasts
            .system_toasts()
            .iter()
            .map(|t| (t.slot, t.portion))
            .collect();
        assert_eq!(placed, [(0, 1.0), (2, 1.0)]);
        // The download is told to go; the warning stays its ten seconds.
        m.system_toast_hide(SystemToastId::PackDownload);
        let toasts = &mut m.advancements.toasts;
        toasts.update_measured(601, 1.0, &slots);
        toasts.update_measured(1202, 1.0, &slots);
        assert_eq!(toasts.system_toasts().len(), 1);
        toasts.update_measured(10_599, 1.0, &slots);
        assert_eq!(toasts.system_toasts()[0].portion, 1.0);
        toasts.update_measured(10_601, 1.0, &slots);
        toasts.update_measured(10_901, 1.0, &slots);
        assert_eq!(toasts.system_toasts()[0].portion, 0.75, "sliding out");
        // A new download after one told to go is a toast of its own.
        m.system_toast_update(
            SystemToastId::PackDownload,
            "Downloading resource pack 1/2",
            None,
        );
        assert_eq!(m.toast_titles().len(), 2);
        // The session ends: its notices go, a failed reload's stays.
        m.packs_load_failed_toast();
        m.advancement_session_over();
        assert_eq!(m.toast_titles(), ["Resource reload failed"]);
    }

    /// Vanilla's own resources that fail to build are not asked for again every frame
    /// (they were, while the assets were stale): once a session, as vanilla retries
    /// nothing; the failure toast shows for its five seconds. Being overtaken by a newer
    /// reload is no failure.
    #[test]
    fn a_failed_vanilla_reload_is_tried_again_only_in_the_next_session() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.packs.session_number = 3;
        m.packs.stale = true;
        m.packs.world_requested = true;
        assert!(m.vanilla_wanted(true, true, false));
        assert!(!m.vanilla_wanted(true, true, true), "not while one builds");
        assert!(
            !m.vanilla_wanted(false, true, false),
            "not outside a session"
        );
        m.vanilla_reload_failed();
        let asked = (0..1000)
            .filter(|_| m.vanilla_wanted(true, true, false) || m.vanilla_wanted(true, false, false))
            .count();
        assert_eq!(asked, 0, "asked again in the session it failed in");
        assert_eq!(m.toast_titles(), ["Resource reload failed"]);
        // Once more: the toast showing says it again (`addOrUpdate`).
        m.vanilla_reload_failed();
        assert_eq!(m.toast_titles(), ["Resource reload failed"]);
        // The next session tries once more.
        m.packs.session_number = 4;
        assert!(m.vanilla_wanted(true, true, false));
        m.packs.world_requested = false;
        m.packs.stale = false;
        assert!(
            m.vanilla_wanted(true, false, false),
            "the first world's assets"
        );
        // Overtaken or of a session that is over: no failure.
        assert!(crate::resource_reload::superseded(
            crate::resource_reload::OVERTAKEN
        ));
        assert!(crate::resource_reload::superseded(
            crate::resource_reload::SESSION_OVER
        ));
        assert!(!crate::resource_reload::superseded("it took too long"));
        assert!(!crate::resource_reload::superseded("no game files"));
    }

    /// F3 + T while a server's packs are built and wait to be put in place: the new reload
    /// has them, and is the one that answers.
    #[test]
    fn a_reload_takes_the_place_of_a_sessions_that_waits() {
        let request = |session, id| {
            Request::new(
                vec![(id, PathBuf::from("/p.zip"))],
                session,
                std::sync::Arc::new([]),
            )
        };
        let built = |session, id| Built {
            request: request(session, id),
            result: Err("not needed here".into()),
            retry: None,
        };
        let mut installs: VecDeque<Built> = [built(0, 1), built(5, 2)].into();
        let mut ours = request(0, 1);
        ours.force = true;
        // Not of a session that is over: that one is dropped, and this isn't with it.
        for session in [None, Some(6)] {
            take_waiting(&mut ours, session, &mut installs);
            assert_eq!((ours.session, installs.len()), (0, 2));
        }
        take_waiting(&mut ours, Some(5), &mut installs);
        assert_eq!((ours.session, ours.packs[0].0, ours.force), (5, 2, true));
        assert_eq!(installs.len(), 1);
        // None of a session's waits: it stays the client's own.
        let mut ours = request(0, 1);
        take_waiting(&mut ours, Some(5), &mut installs);
        assert_eq!((ours.session, installs.len()), (0, 1));
    }

    /// The player's packs chosen are read at start-up and the resources asked for with
    /// them; F3 + T lists the folder again (a pack gone from it is dropped) and asks
    /// again even for the same packs; a failed reload with them deselects them all
    /// (saved so), shows the toast and asks again without them.
    #[test]
    fn the_players_packs_are_used_from_start_up_until_they_fail() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let dir = tempfile::tempdir().unwrap();
        let format = ruthenium_assets::pack_meta::Format::game().major;
        for name in ["a", "b"] {
            let p = dir.path().join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(
                p.join("pack.mcmeta"),
                format!(
                    r#"{{"pack":{{"description":"","min_format":{format},"max_format":{format}}}}}"#
                ),
            )
            .unwrap();
        }
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.set_pack_folder(Some(dir.path().to_owned()));
        m.settings.settings.resource_packs.packs = vec![
            "vanilla".into(),
            "file/a".into(),
            "b".into(),
            "file/gone".into(),
        ];
        m.local_packs_start();
        let ids = |r: &Request| -> Vec<String> { r.local.iter().map(|e| e.id.clone()).collect() };
        let [r] = m.packs.wanted.as_slice() else {
            panic!("{:?}", m.packs.wanted)
        };
        assert_eq!(ids(r), ["vanilla", "file/a", "file/b"]);
        assert!(r.session == 0 && !r.force && r.packs.is_empty());
        // Started once only.
        m.local_packs_start();
        assert_eq!(m.packs.wanted.len(), 1);
        m.packs.wanted.clear();
        std::fs::remove_dir_all(dir.path().join("b")).unwrap();
        m.reload_resource_packs();
        let [r] = m.packs.wanted.as_slice() else {
            panic!("{:?}", m.packs.wanted)
        };
        assert_eq!(ids(r), ["vanilla", "file/a"]);
        assert!(r.force);
        m.packs.wanted.clear();
        m.reload_resource_packs();
        assert!(m.packs.wanted[0].force, "the same packs, made again");
        m.packs.wanted.clear();
        m.local_packs_failed(true);
        assert!(m.settings.settings.resource_packs.packs.is_empty());
        assert_eq!(m.toast_titles(), ["Resource reload failed"]);
        let [r] = m.packs.wanted.as_slice() else {
            panic!("{:?}", m.packs.wanted)
        };
        assert!(crate::local_packs::is_vanilla(&r.local) && r.force);
        // Without a folder (`--local-packs off`): vanilla's alone, whatever was chosen.
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.settings.settings.resource_packs.packs = vec!["file/a".into()];
        m.local_packs_start();
        assert!(m.packs.wanted.is_empty());
    }

    /// While the setup prepares the game files the packs chosen are let be; they are read
    /// once it is over.
    #[test]
    fn the_players_packs_wait_for_the_setup() {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("packs/a");
        std::fs::create_dir_all(&p).unwrap();
        let format = ruthenium_assets::pack_meta::Format::game().major;
        let meta = format!(
            r#"{{"pack":{{"description":"","min_format":{format},"max_format":{format}}}}}"#
        );
        std::fs::write(p.join("pack.mcmeta"), meta).unwrap();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.set_pack_folder(Some(dir.path().join("packs")));
        let chosen: Vec<String> = ["vanilla", "programmer_art", "file/a"]
            .map(str::to_owned)
            .into();
        m.settings.settings.resource_packs.packs = chosen.clone();
        m.start_setup(ruthenium_prepare::job::Request {
            version: ruthenium_prepare::supported_version(),
            cache: dir.path().join("game"),
            env: Default::default(),
            from: None,
            java: None,
            exporters: None,
            download: None,
        });
        m.local_packs_start();
        assert!(m.packs.repository.is_none() && m.packs.wanted.is_empty());
        assert_eq!(m.settings.settings.resource_packs.packs, chosen);
        m.setup = None;
        m.local_packs_start();
        assert!(m.packs.repository.is_some());
        assert_eq!(m.packs.wanted.len(), 1);
    }

    /// The swap back to vanilla's sounds, made late, doesn't undo the next server's.
    #[test]
    fn a_late_sound_swap_is_dropped() {
        let swaps = SoundSwaps::default();
        let mut made = Vec::new();
        let vanilla = swaps.begin();
        swaps.now(|| made.push("B"));
        assert!(!swaps.finish(vanilla, || made.push("vanilla")));
        assert_eq!(made, ["B"]);
        // On time, it is made.
        let vanilla = swaps.begin();
        assert!(swaps.finish(vanilla, || made.push("vanilla")));
        assert_eq!(made, ["B", "vanilla"]);
    }

    /// Vanilla's toast texts, and `Unit.humanReadable`.
    #[test]
    fn the_toast_reads_as_vanillas() {
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 << 20), "5.0 MB");
        let t = PackToast::Progress {
            count: 1,
            total: 2,
            progress: Some(DownloadProgress::Percent(40)),
        };
        assert_eq!(
            toast_lines(&t),
            Some((
                "Downloading resource pack 1/2".into(),
                Some("Progress: 40%".into())
            ))
        );
        assert_eq!(
            toast_lines(&PackToast::Failed {
                failed: 1,
                total: 2
            }),
            Some(("1 out of 2 pack(s) failed to download".into(), None))
        );
        assert_eq!(toast_lines(&PackToast::Hide), None);
    }
}
